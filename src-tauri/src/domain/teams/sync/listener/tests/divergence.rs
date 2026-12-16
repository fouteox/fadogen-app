use super::*;

/// A history founded by an admin with two plain members under one data key, which the
/// unmergeable reconciliation tests extend on each branch and seal as that admin.
struct Divergence {
    admin_secret: String,
    admin: TeamMember,
    first_pk: String,
    second_pk: String,
    founder_sk: ed25519_dalek::SigningKey,
    signing_key: ed25519_dalek::SigningKey,
    base: Vec<ControlOp>,
    anchor: String,
}

impl Divergence {
    fn new() -> Self {
        let admin_secret = crypto::test_helpers::generate_secret_key();
        let (founder_sk, founder_vk) = crypto::generate_signing_keypair().unwrap();
        let admin = TeamMember {
            public_key: crypto::test_helpers::get_public_key(&admin_secret),
            name: "admin".to_string(),
            role: TeamRole::Admin,
            added_at: "2025-01-01T00:00:00Z".to_string(),
            signing_identity: crypto::verifying_key_to_base64(&founder_vk),
        };
        let first_pk =
            crypto::test_helpers::get_public_key(&crypto::test_helpers::generate_secret_key());
        let second_pk =
            crypto::test_helpers::get_public_key(&crypto::test_helpers::generate_secret_key());
        let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();
        let mut base = vec![add_op(
            &admin.public_key,
            &admin.signing_identity,
            TeamRole::Admin,
            vec![],
            &founder_sk,
        )];
        for pk in [&first_pk, &second_pk] {
            let parents = vec![base.last().unwrap().id()];
            base.push(add_op(
                pk,
                &format!("id-{pk}"),
                TeamRole::Member,
                parents,
                &founder_sk,
            ));
        }
        let parents = vec![base.last().unwrap().id()];
        base.push(op(
            ControlOpKind::RotateDataKey {
                new_team_vk: crypto::verifying_key_to_base64(&verifying_key),
            },
            parents,
            &founder_sk,
        ));
        let anchor = control::test_support::genesis_hash(&base);
        Self {
            admin_secret,
            admin,
            first_pk,
            second_pk,
            founder_sk,
            signing_key,
            base,
            anchor,
        }
    }

    /// The shared history followed by `kind`, as one branch writes it.
    fn log(&self, kind: ControlOpKind) -> Vec<ControlOp> {
        let mut log = self.base.clone();
        let parents = vec![log.last().unwrap().id()];
        log.push(op(kind, parents, &self.founder_sk));
        log
    }

    /// A branch sealed under `log` that lists the admin and the plain members of
    /// `member_pks` at `generation`, with `incidents`, as the admin decrypts it.
    fn branch(
        &self,
        log: &[ControlOp],
        member_pks: &[&str],
        generation: u64,
        incidents: Vec<crate::domain::servers::deployment::secrets::SecretIncident>,
    ) -> DecryptedTeam {
        let mut members = vec![self.admin.clone()];
        members.extend(member_pks.iter().map(|pk| member(pk)));
        let payload = TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: incidents,
            retired_integrations: Vec::new(),
            name: "T".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members,
            rotation_generation: generation,
        };
        let snapshot = crdt::snapshot_from_payload(&payload).unwrap();
        let blob = envelope::create_team_blob(
            &payload.members,
            &snapshot,
            &auth(&self.signing_key, log, 1),
        )
        .unwrap();
        self.decrypt(&blob)
    }

    fn decrypt(&self, blob: &str) -> DecryptedTeam {
        envelope::decrypt_team_blob(blob, &self.admin_secret, &self.anchor).unwrap()
    }

    fn promotion(&self) -> ControlOpKind {
        ControlOpKind::ChangeRole {
            public_key: self.first_pk.clone(),
            role: TeamRole::Admin,
        }
    }

    fn role_of_first(&self, team: &DecryptedTeam) -> TeamRole {
        team.payload
            .members
            .iter()
            .find(|m| m.public_key == self.first_pk)
            .unwrap()
            .role
    }
}

/// A loser holding a removal the winner lacks, and no site-secret record, still
/// re-signs the winner's snapshot: adopting the winner verbatim would drop the
/// removal, which the winner then recovers only if it fetches the loser's own blob.
#[test]
fn loser_blob_carries_a_removal_the_winner_lacks_without_any_record() {
    let fx = Divergence::new();
    let removal = |public_key: &str| ControlOpKind::RemoveMember {
        public_key: public_key.to_string(),
    };
    let winner = fx.branch(&fx.log(removal(&fx.first_pk)), &[&fx.second_pk], 1, vec![]);
    let loser = fx.branch(&fx.log(removal(&fx.second_pk)), &[&fx.first_pk], 1, vec![]);

    let (blob, _) = build_loser_blob(&loser, &winner)
        .unwrap()
        .expect("the loser holds a removal the winner lacks");
    let carried = fx.decrypt(&blob);
    assert!(
        carried
            .payload
            .members
            .iter()
            .all(|m| m.public_key != fx.first_pk && m.public_key != fx.second_pk),
        "each branch's removal revokes its member"
    );
    assert_eq!(
        carried.payload.rotation_generation, 2,
        "the removal only the loser carried advances the generation"
    );
    assert!(
        build_loser_blob(&winner, &carried).unwrap().is_none(),
        "a loser whose removals the winner reflects adopts it verbatim"
    );
}

/// A loser whose log promotes a member the winner still lists as a plain member
/// re-signs the winner's snapshot with that role, and revokes no one.
#[test]
fn loser_blob_carries_a_role_the_winner_lacks() {
    let fx = Divergence::new();
    let members = [fx.first_pk.as_str(), fx.second_pk.as_str()];
    let winner = fx.branch(&fx.base, &members, 0, vec![]);
    let loser = fx.branch(&fx.log(fx.promotion()), &members, 0, vec![]);

    let (blob, _) = build_loser_blob(&loser, &winner)
        .unwrap()
        .expect("the loser's log sets a role the winner lacks");
    let carried = fx.decrypt(&blob);
    assert_eq!(fx.role_of_first(&carried), TeamRole::Admin);
    assert_eq!(carried.payload.rotation_generation, 0);
}

/// A winner whose member list contradicts a role the loser's log sets re-signs its
/// own snapshot with that role, instead of keeping and re-pushing a blob that the
/// unioned control plane contradicts.
#[test]
fn winner_blob_carries_a_role_only_the_loser_holds() {
    let fx = Divergence::new();
    let members = [fx.first_pk.as_str(), fx.second_pk.as_str()];
    let winner = fx.branch(&fx.base, &members, 0, vec![]);
    let loser = fx.branch(&fx.log(fx.promotion()), &members, 0, vec![]);

    let (blob, _) = build_winner_blob(&winner, &loser)
        .unwrap()
        .expect("the loser's log sets a role the winner lacks");
    let reconciled = fx.decrypt(&blob);
    assert_eq!(fx.role_of_first(&reconciled), TeamRole::Admin);
    assert_eq!(reconciled.payload.rotation_generation, 0);
}
