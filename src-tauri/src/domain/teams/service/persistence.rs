use super::*;

impl TeamService {
    /// Rebuilds the team blob with updated payload, saves to DB.
    /// Returns (blob_content, new_version) for sync broadcast.
    pub(super) async fn rebuild_blob(
        &self,
        team_id: &str,
        payload: &envelope::TeamPayload,
        decrypted: &envelope::DecryptedTeam,
    ) -> Result<BlobUpdate> {
        self.rebuild_blob_internal(team_id, payload, decrypted, false, SizePolicy::Unrefusable)
            .await
    }

    /// Resolves the data key for the next blob, rotating it when `rotate_key` is set
    /// (an admin was removed or demoted, so the old signing key must be invalidated).
    /// A rotation mints a fresh keypair whose verifying key the caller emits as a
    /// `RotateDataKey` control op, its authority, no longer a key-chain certificate.
    pub(super) fn resolve_signing_material(
        decrypted: &envelope::DecryptedTeam,
        rotate_key: bool,
    ) -> Result<SigningMaterial> {
        if rotate_key {
            let (new_sk, new_vk) = crypto::generate_signing_keypair()?;
            Ok(SigningMaterial {
                signing_key: new_sk,
                verifying_key: new_vk,
            })
        } else {
            Ok(SigningMaterial {
                signing_key: crypto::signing_key_from_base64(decrypted.require_signing_key()?)?,
                verifying_key: crypto::verifying_key_from_base64(&decrypted.team_verifying_key)?,
            })
        }
    }

    /// Builds and persists the next team blob under an already-resolved authority:
    /// signing key, control log and version. Shared by the normal rebuild and the
    /// removal rebuild (which also needs the resolved keys to additionally sign a
    /// tombstone).
    ///
    /// `base_snapshot` is the current blob's Loro snapshot; the target `payload`
    /// is applied *onto* it so the CRDT op history carries forward and remote
    /// peers merge the result against their own concurrent edits.
    ///
    /// Once the carried-forward history outgrows the retention threshold the
    /// snapshot is compacted ([`crdt::compact_if_oversized`]) before signing,
    /// bounding the otherwise-unbounded blob growth of a long-lived team. The
    /// compacted snapshot keeps the same version, so this mutation's version bump
    /// still propagates it to peers (they adopt and shrink); only a peer staler
    /// than the retained window must re-onboard.
    ///
    /// With [`SizePolicy::GrowthBudget`], a blob past the growth budget is refused
    /// before anything is persisted.
    pub(super) async fn build_and_persist_blob(
        &self,
        team_id: &str,
        payload: &envelope::TeamPayload,
        base_snapshot: &[u8],
        authority: &envelope::BlobAuthority<'_>,
        policy: SizePolicy,
    ) -> Result<String> {
        let new_blob = self.build_blob(payload, base_snapshot, authority, policy)?;
        self.repo.update_blob(team_id, &new_blob).await?;
        Ok(new_blob)
    }

    /// Builds the next team blob as [`Self::build_and_persist_blob`] does, without
    /// persisting it.
    fn build_blob(
        &self,
        payload: &envelope::TeamPayload,
        base_snapshot: &[u8],
        authority: &envelope::BlobAuthority<'_>,
        policy: SizePolicy,
    ) -> Result<String> {
        let snapshot = crdt::apply_onto(base_snapshot, payload)?;
        let snapshot = crdt::compact_if_oversized(&snapshot)?;
        let new_blob = envelope::create_team_blob(&payload.members, &snapshot, authority)?;
        if policy == SizePolicy::GrowthBudget && new_blob.len() > self.growth_budget_bytes {
            return Err(Self::too_large_to_synchronize());
        }
        Ok(new_blob)
    }

    /// Extends the carried control log with the ops for this mutation: the
    /// member-set diff (decrypted → target `payload`), plus a `RotateDataKey` for the
    /// freshly minted key when the data key is being rotated. Authored by the current
    /// user's control-plane identity. The single seam both rebuild paths share.
    fn next_control_log(
        &self,
        payload: &envelope::TeamPayload,
        decrypted: &envelope::DecryptedTeam,
        material: &SigningMaterial,
        rotate_key: bool,
    ) -> Result<Vec<ControlOp>> {
        let author_sk = self.get_my_signing_keypair()?;
        let rotate_data_key =
            rotate_key.then(|| crypto::verifying_key_to_base64(&material.verifying_key));
        Ok(Self::extend_control_log(
            &decrypted.control_log,
            &decrypted.payload.members,
            &payload.members,
            rotate_data_key.as_deref(),
            &author_sk,
        ))
    }

    pub(super) async fn rebuild_blob_internal(
        &self,
        team_id: &str,
        payload: &envelope::TeamPayload,
        decrypted: &envelope::DecryptedTeam,
        rotate_key: bool,
        policy: SizePolicy,
    ) -> Result<BlobUpdate> {
        let material = Self::resolve_signing_material(decrypted, rotate_key)?;
        let new_version = decrypted.version + 1;
        let control_log = self.next_control_log(payload, decrypted, &material, rotate_key)?;
        let new_blob = self
            .build_and_persist_blob(
                team_id,
                payload,
                &decrypted.snapshot,
                &envelope::BlobAuthority {
                    signing_key: &material.signing_key,
                    control_log: &control_log,
                    version: new_version,
                },
                policy,
            )
            .await?;

        Ok((new_blob, new_version))
    }

    /// Rebuilds the team blob after a member removal and additionally produces a
    /// tombstone blob addressed to the removed member.
    ///
    /// The blob and the tombstone are written in one transaction, so that no removal
    /// persists without its tombstone, and a failure to record the tombstone fails the
    /// removal as a failure to write the blob does. The sync layer serves the tombstone to
    /// the removed member alone and announces it again while it waits, across restarts of
    /// this device, until its retention ends. A member offline beyond that keeps a stale
    /// local copy until they leave manually (the listener never deletes a team from an
    /// unauthenticated frame).
    pub(super) async fn rebuild_blob_for_removal(
        &self,
        team_id: &str,
        payload: &envelope::TeamPayload,
        decrypted: &envelope::DecryptedTeam,
        removed_pubkey: &str,
        removed_signing_identity: String,
        rotate_key: bool,
    ) -> Result<RemovalUpdate> {
        let material = Self::resolve_signing_material(decrypted, rotate_key)?;
        let new_version = decrypted.version + 1;
        let control_log = self.next_control_log(payload, decrypted, &material, rotate_key)?;
        let authority = envelope::BlobAuthority {
            signing_key: &material.signing_key,
            control_log: &control_log,
            version: new_version,
        };
        let new_blob = self.build_blob(
            payload,
            &decrypted.snapshot,
            &authority,
            SizePolicy::Unrefusable,
        )?;

        // The tombstone carries the post-removal log (it includes the RemoveMember),
        // so a removed member authenticates their own eviction from the DAG fold.
        let tombstone = envelope::create_tombstone_blob(
            removed_pubkey,
            &payload.members,
            &payload.name,
            &authority,
        )?;

        // The blob and its tombstone are written together, so that a restart of this device
        // still serves the tombstone to every device of the removed member until its
        // retention ends.
        let now = chrono::Utc::now();
        let recorded = crate::domain::teams::model::TombstoneRow {
            blob_hash: crypto::sha256_hex(tombstone.as_bytes()),
            team_id: team_id.to_string(),
            recipient: removed_signing_identity.clone(),
            blob: tombstone.clone(),
            version: new_version as i64,
            expires_at: crate::domain::teams::sync::blob_transfer::tombstone_expiry(now),
        };
        self.repo
            .write_removal(team_id, &new_blob, &recorded, &now.to_rfc3339())
            .await?;

        Ok(RemovalUpdate {
            blob: (new_blob, new_version),
            tombstone: Some((tombstone, new_version)),
            removed_signing_identity,
        })
    }
}
