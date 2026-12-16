use super::*;

impl TeamService {
    /// Creates a fresh data key + initial blob (version 1).
    /// Returns `(blob_content, genesis_hash)`, the genesis hash being the pinned
    /// control-plane TOFU anchor for the new team.
    ///
    /// The control log is seeded with the **genesis** op (the founder self-adds as
    /// admin, signed by their individual `creator_signing_key`, the TOFU anchor of
    /// the control plane, design §5.1) immediately followed by a `RotateDataKey`
    /// establishing the freshly minted team data key. Both are produced via the same
    /// [`Self::extend_control_log`] assembly point as every later mutation (the
    /// empty→{founder} diff yields the parentless self-signed genesis; the
    /// `rotate_data_key` argument appends the initial `RotateDataKey`). Seeding the
    /// rotation here makes [`control::fold`]'s `data_key()` the sole source of truth for
    /// the key that signs the payload from creation onward.
    pub(super) fn create_initial_blob(
        payload: &envelope::TeamPayload,
        creator_signing_key: &ed25519_dalek::SigningKey,
    ) -> Result<(String, String)> {
        let (signing_key, verifying_key) = crypto::generate_signing_keypair()?;
        let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);

        let control_log = Self::extend_control_log(
            &[],
            &[],
            &payload.members,
            Some(&vk_b64),
            creator_signing_key,
        );
        // The genesis hash is the control-plane TOFU anchor pinned for this team.
        let genesis_hash = control::fold::genesis(&control_log)
            .ok_or_else(|| TeamError::Crdt("genesis op missing from initial control log".into()))?
            .id()
            .to_hex();

        let snapshot = crdt::snapshot_from_payload(payload)?;
        let blob_content = envelope::create_team_blob(
            &payload.members,
            &snapshot,
            &envelope::BlobAuthority {
                signing_key: &signing_key,
                control_log: &control_log,
                version: 1,
            },
        )?;

        Ok((blob_content, genesis_hash))
    }

    /// The control plane's single op-production point. Given the existing `base` log
    /// and the member set before/after a mutation, it derives the membership ops
    /// (`AddMember`/`RemoveMember`/`ChangeRole`, [`Self::membership_diff`]) plus an
    /// optional `RotateDataKey`, and appends each, extending the log's current heads,
    /// signed by `author_sk` (the acting member's control-plane identity). Deriving
    /// the ops from the member-set diff keeps every mutation (and the genesis) on one
    /// code path. The genesis falls out naturally: `old = []` → a single parentless
    /// self-signed `AddMember`.
    ///
    /// The produced log is the authority source from the P2.3a cutover on: decrypt
    /// folds it ([`control::fold::resolve`]) for the current data key + role. The parity
    /// tests still validate it against the data plane on the write path.
    pub(super) fn extend_control_log(
        base: &[ControlOp],
        old_members: &[TeamMember],
        new_members: &[TeamMember],
        rotate_data_key: Option<&str>,
        author_sk: &ed25519_dalek::SigningKey,
    ) -> Vec<ControlOp> {
        let mut log = base.to_vec();
        let kinds = Self::membership_diff(old_members, new_members)
            .into_iter()
            .chain(rotate_data_key.map(|vk| ControlOpKind::RotateDataKey {
                new_team_vk: vk.to_string(),
            }));
        for kind in kinds {
            let parents = control::fold::heads(&log);
            log.push(ControlOp::signed(kind, parents, author_sk));
        }
        log
    }

    /// The control ops that transform `old` into `new` (keyed by age public key),
    /// in a deterministic order (removals, then changes/adds by public key). A pure
    /// id change is a re-pin (`AddMember`, which also carries the role); a role-only
    /// change is a `ChangeRole`.
    fn membership_diff(old: &[TeamMember], new: &[TeamMember]) -> Vec<ControlOpKind> {
        use std::collections::BTreeMap;
        let old_by: BTreeMap<&str, &TeamMember> =
            old.iter().map(|m| (m.public_key.as_str(), m)).collect();
        let new_by: BTreeMap<&str, &TeamMember> =
            new.iter().map(|m| (m.public_key.as_str(), m)).collect();

        let mut ops = Vec::new();
        for pk in old_by.keys() {
            if !new_by.contains_key(pk) {
                ops.push(ControlOpKind::RemoveMember {
                    public_key: (*pk).to_string(),
                });
            }
        }
        for (pk, m) in &new_by {
            match old_by.get(pk) {
                None => ops.push(ControlOpKind::AddMember {
                    public_key: m.public_key.clone(),
                    signing_identity: m.signing_identity.clone(),
                    role: m.role,
                }),
                Some(prev) if prev.signing_identity != m.signing_identity => {
                    ops.push(ControlOpKind::AddMember {
                        public_key: m.public_key.clone(),
                        signing_identity: m.signing_identity.clone(),
                        role: m.role,
                    });
                }
                Some(prev) if prev.role != m.role => ops.push(ControlOpKind::ChangeRole {
                    public_key: m.public_key.clone(),
                    role: m.role,
                }),
                Some(_) => {}
            }
        }
        ops
    }
}
