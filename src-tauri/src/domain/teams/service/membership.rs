use super::*;

impl TeamService {
    /// Removes a member from a team.
    /// Only admins can remove members, and only an admin senior to them another admin.
    /// Cannot remove yourself.
    /// If the removed member was an admin, triggers a signing key rotation.
    /// The removal revokes trust in published site secrets, so it first waits for
    /// this device's publications in flight.
    pub async fn remove_member(&self, team_id: &str, public_key: &str) -> Result<RemovalUpdate> {
        // The lease is taken before the blob lock, like every trust-revoking change.
        let _publications =
            crate::domain::servers::deployment::secrets::lease::exclusive(team_id).await;
        let (_guard, decrypted) = self.lock_and_load_admin(team_id).await?;

        let my_pubkey = self.get_my_public_key()?;
        if public_key == my_pubkey {
            return Err(TeamError::CannotRemoveSelf(
                "Use leave team instead".to_string(),
            ));
        }

        let target = decrypted
            .payload
            .members
            .iter()
            .find(|m| m.public_key == public_key)
            .ok_or_else(|| TeamError::MemberNotFound(public_key.to_string()))?;
        let target_was_admin = target.role == TeamRole::Admin;
        let removed_signing_identity = target.signing_identity.clone();

        if target_was_admin {
            Self::guard_last_admin(&decrypted.payload.members, public_key)?;
            self.guard_seniority(&decrypted, target)?;
        }

        let mut payload = decrypted.payload.clone();
        payload.members.retain(|m| m.public_key != public_key);
        Self::record_member_removal(&mut payload)?;

        self.rebuild_blob_for_removal(
            team_id,
            &payload,
            &decrypted,
            public_key,
            removed_signing_identity,
            target_was_admin,
        )
        .await
    }

    /// Updates a member's role.
    /// Only admins can update roles, and only an admin senior to them demotes another.
    /// If demoting an admin (Admin → Member), triggers a signing key rotation.
    pub async fn update_member_role(
        &self,
        team_id: &str,
        public_key: &str,
        new_role: TeamRole,
    ) -> Result<(TeamMember, BlobUpdate)> {
        self.edit_member(team_id, public_key, None, new_role).await
    }

    /// Updates a member's name and role.
    /// Only admins can update members.
    ///
    /// Mirrors the last-admin, seniority and rotation discipline of
    /// [`Self::update_member_role`] and [`Self::remove_member`]: demoting an admin folds
    /// to a `ChangeRole→Member` the control plane may reject, so it is guarded here too,
    /// the team can never be left admin-less and the control log can never diverge from
    /// the payload. A demotion additionally rotates the team signing key, invalidating
    /// the one the demoted admin still holds.
    ///
    /// A member's age public key is deliberately **not** mutable here. `signing_identity`
    /// is HKDF-derived from the member's own age *private* key, which an admin never
    /// holds, so an admin-driven re-key could only ever carry the *old* signing identity
    ///, the re-keyed member would then fail the fold's authority check ([`control`]).
    /// Replacing a lost or compromised key is done through [`Self::remove_member`] plus a
    /// fresh invitation, the only path that pins the new `signing_identity` at join.
    pub async fn update_member(
        &self,
        team_id: &str,
        public_key: &str,
        name: &str,
        role: TeamRole,
    ) -> Result<(TeamMember, BlobUpdate)> {
        self.edit_member(team_id, public_key, Some(name), role)
            .await
    }

    async fn edit_member(
        &self,
        team_id: &str,
        public_key: &str,
        name: Option<&str>,
        role: TeamRole,
    ) -> Result<(TeamMember, BlobUpdate)> {
        let (_guard, decrypted) = self.lock_and_load_admin(team_id).await?;
        let mut payload = decrypted.payload.clone();
        let member = payload
            .members
            .iter_mut()
            .find(|member| member.public_key == public_key)
            .ok_or_else(|| TeamError::MemberNotFound(public_key.to_string()))?;
        let demoting = member.role == TeamRole::Admin && role == TeamRole::Member;
        if demoting {
            Self::guard_last_admin(&decrypted.payload.members, public_key)?;
            self.guard_seniority(&decrypted, member)?;
        }
        if let Some(name) = name {
            name.clone_into(&mut member.name);
        }
        member.role = role;
        let updated = member.clone();
        let blob = self
            .rebuild_blob_internal(
                team_id,
                &payload,
                &decrypted,
                demoting,
                SizePolicy::Unrefusable,
            )
            .await?;
        Ok((updated, blob))
    }

    /// Adds a member to a team. Re-reads the current blob under the per-team lock
    /// so the rebuild base is never a stale snapshot raced by another mutation.
    pub async fn add_member(
        &self,
        team_id: &str,
        public_key: &str,
        signing_identity: &str,
        name: &str,
        role: TeamRole,
    ) -> Result<(TeamMember, BlobUpdate)> {
        let (_guard, decrypted) = self.lock_and_load_admin(team_id).await?;

        let mut payload = decrypted.payload.clone();
        // An identity belongs to one key, which the control plane enforces.
        if payload
            .members
            .iter()
            .any(|m| m.public_key == public_key || m.signing_identity == signing_identity)
        {
            return Err(TeamError::MemberAlreadyExists(public_key.to_string()));
        }

        let member = TeamMember {
            public_key: public_key.to_string(),
            name: name.to_string(),
            role,
            added_at: crate::infra::now_rfc3339(),
            signing_identity: signing_identity.to_string(),
        };
        payload.members.push(member.clone());

        let blob_update = self
            .rebuild_blob_internal(
                team_id,
                &payload,
                &decrypted,
                false,
                SizePolicy::GrowthBudget,
            )
            .await?;
        Ok((member, blob_update))
    }

    /// Checks that this device's user may end the role of the admin `target`, which the
    /// control plane only grants to an admin senior to them, or to themself.
    fn guard_seniority(
        &self,
        decrypted: &envelope::DecryptedTeam,
        target: &TeamMember,
    ) -> Result<()> {
        let me = crypto::verifying_key_to_base64(&self.get_my_signing_keypair()?.verifying_key());
        let authority = control::fold::resolve(&decrypted.control_log).state;
        if !authority.may_end_admin_role(&me, &target.public_key) {
            return Err(TeamError::NotSeniorAdmin(target.name.clone()));
        }
        Ok(())
    }

    /// Checks that removing/demoting the target admin still leaves at least one admin.
    fn guard_last_admin(members: &[TeamMember], target_public_key: &str) -> Result<()> {
        let has_other_admin = members
            .iter()
            .any(|m| m.role == TeamRole::Admin && m.public_key != target_public_key);
        if !has_other_admin {
            return Err(TeamError::LastAdmin(
                "Cannot remove or demote the last admin".into(),
            ));
        }
        Ok(())
    }
}
