use super::decision::*;
use super::merge::*;
use super::*;
use crate::domain::teams::envelope::{DecryptedTeam, TeamPayload};
use crate::domain::teams::model::{HostAccess, TeamMember, TeamRole};

const SELF_PK: &str = "age1self";
const OTHER_PK: &str = "age1other";

fn member(public_key: &str) -> TeamMember {
    TeamMember {
        public_key: public_key.to_string(),
        name: "n".to_string(),
        role: TeamRole::Member,
        added_at: "2025-01-01T00:00:00Z".to_string(),
        signing_identity: format!("id-{public_key}"),
    }
}

/// Builds a decrypted view; `is_member` is derived from whether `SELF_PK` (the
/// classify tests' "us") is in the member set, mirroring how the real decrypt sets
/// it from the fold.
fn decrypted(version: u64, member_pks: &[&str]) -> DecryptedTeam {
    DecryptedTeam {
        payload: TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: vec![],
            retired_integrations: vec![],
            name: "T".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: member_pks.iter().map(|pk| member(pk)).collect(),
            rotation_generation: 0,
        },
        snapshot: Vec::new(),
        is_admin: false,
        is_member: member_pks.contains(&SELF_PK),
        version,
        team_verifying_key: "vk".to_string(),
        team_signing_key: None,
        control_log: vec![],
    }
}

/// Bundles the signing key + control log into a [`BlobAuthority`].
fn auth<'a>(
    signing_key: &'a ed25519_dalek::SigningKey,
    control_log: &'a [control::op::ControlOp],
    version: u64,
) -> envelope::BlobAuthority<'a> {
    envelope::BlobAuthority {
        signing_key,
        control_log,
        version,
    }
}

// =========================================================================
// FORK AUTHORITY / ECLIPSE RECOVERY (#4, the C1 regression tests)
// =========================================================================

/// The full eclipse scenario, materialized once: a v1 team (founder A2, admin A1,
/// a victim), the survivor's legit branch (A2 removes A1 and rotates to K2), and
/// the removed admin's SAME-GENESIS forged branch (evil rotation + an accomplice
/// admitted as admin), plus an extension of the forged branch (the attacker keeps
/// signing). All blobs are real and decryptable, the forged ones verify standalone
/// by construction (§2: a never-informed peer cannot reject them).
struct EclipseFixture {
    anchor: String,
    a1_secret: String,
    acc_secret: String,
    victim_secret: String,
    vk2_b64: String,
    blob_v1: String,
    legit_blob: String,
    evil_blob: String,
    evil_blob_extended: String,
}

fn eclipse_fixture(victim_role: TeamRole) -> EclipseFixture {
    use crate::domain::teams::control::op::{ControlOp, ControlOpKind};

    let a1_secret = crypto::test_helpers::generate_secret_key();
    let a1_pk = crypto::test_helpers::get_public_key(&a1_secret);
    let a2_secret = crypto::test_helpers::generate_secret_key();
    let a2_pk = crypto::test_helpers::get_public_key(&a2_secret);
    let victim_secret = crypto::test_helpers::generate_secret_key();
    let victim_pk = crypto::test_helpers::get_public_key(&victim_secret);
    let acc_secret = crypto::test_helpers::generate_secret_key();
    let acc_pk = crypto::test_helpers::get_public_key(&acc_secret);

    let (a1_id_sk, a1_id_vk) = crypto::signing_keypair_from_seed(&[0xA1; 32]);
    let a1_id = crypto::verifying_key_to_base64(&a1_id_vk);
    let (a2_id_sk, a2_id_vk) = crypto::signing_keypair_from_seed(&[0xA2; 32]);
    let a2_id = crypto::verifying_key_to_base64(&a2_id_vk);

    let (sk1, vk1) = crypto::generate_signing_keypair().unwrap();
    let vk1_b64 = crypto::verifying_key_to_base64(&vk1);
    let (sk2, vk2) = crypto::generate_signing_keypair().unwrap();
    let vk2_b64 = crypto::verifying_key_to_base64(&vk2);
    let (evil_sk, evil_vk) = crypto::generate_signing_keypair().unwrap();
    let (evil2_sk, evil2_vk) = crypto::generate_signing_keypair().unwrap();

    let add = |sk: &ed25519_dalek::SigningKey, pk: &str, id: &str, role, parents| {
        ControlOp::signed(
            ControlOpKind::AddMember {
                public_key: pk.to_string(),
                signing_identity: id.to_string(),
                role,
            },
            parents,
            sk,
        )
    };
    let rotate = |sk: &ed25519_dalek::SigningKey, vk: &ed25519_dalek::VerifyingKey, parents| {
        ControlOp::signed(
            ControlOpKind::RotateDataKey {
                new_team_vk: crypto::verifying_key_to_base64(vk),
            },
            parents,
            sk,
        )
    };

    // v1: A2 founds, adds A1 (admin) + the victim, rotates in K1.
    let g = add(&a2_id_sk, &a2_pk, &a2_id, TeamRole::Admin, vec![]);
    let add_a1 = add(
        &a2_id_sk,
        &a1_pk,
        &a1_id,
        TeamRole::Admin,
        control::fold::heads(std::slice::from_ref(&g)),
    );
    let add_v = add(
        &a2_id_sk,
        &victim_pk,
        "id-victim",
        victim_role,
        control::fold::heads(&[g.clone(), add_a1.clone()]),
    );
    let rot1 = rotate(
        &a2_id_sk,
        &vk1,
        control::fold::heads(&[g.clone(), add_a1.clone(), add_v.clone()]),
    );
    let v1_log = vec![g, add_a1, add_v, rot1];
    let anchor = control::test_support::genesis_hash(&v1_log);

    let mut a1_m = member(&a1_pk);
    a1_m.role = TeamRole::Admin;
    let mut a2_m = member(&a2_pk);
    a2_m.role = TeamRole::Admin;
    let mut victim_m = member(&victim_pk);
    victim_m.role = victim_role;
    let members_v1 = vec![a1_m.clone(), a2_m.clone(), victim_m.clone()];

    let payload_v1 = TeamPayload {
        deployment_sites: vec![],
        site_secret_emissions: vec![],
        site_secret_incidents: vec![],
        retired_integrations: vec![],
        name: "Team".to_string(),
        description: None,
        topic_id: None,
        integrations: vec![],
        servers: vec![],
        members: members_v1.clone(),
        rotation_generation: 0,
    };
    let base_snap = crdt::snapshot_from_payload(&payload_v1).unwrap();
    let blob_v1 =
        envelope::create_team_blob(&members_v1, &base_snap, &auth(&sk1, &v1_log, 1)).unwrap();
    assert_eq!(
        envelope::decrypt_team_blob(&blob_v1, &victim_secret, &anchor)
            .unwrap()
            .team_verifying_key,
        vk1_b64
    );

    // Legit branch: A2 removes A1 and rotates to K2.
    let rm_a1 = ControlOp::signed(
        ControlOpKind::RemoveMember {
            public_key: a1_pk.clone(),
        },
        control::fold::heads(&v1_log),
        &a2_id_sk,
    );
    let rot2 = rotate(&a2_id_sk, &vk2, vec![rm_a1.id()]);
    let mut legit_log = v1_log.clone();
    legit_log.extend([rm_a1, rot2]);

    let members_v2 = vec![a2_m, victim_m];
    let mut legit_payload = payload_v1.clone();
    legit_payload.members = members_v2.clone();
    legit_payload.rotation_generation = 1;
    let legit_snap = crdt::apply_onto(&base_snap, &legit_payload).unwrap();
    let legit_blob =
        envelope::create_team_blob(&members_v2, &legit_snap, &auth(&sk2, &legit_log, 2)).unwrap();

    // Forged branch (same genesis): the removed admin rotates to a key they
    // control and admits an accomplice as admin, both valid in the pre-removal
    // causal context their branch forks from.
    let rot_evil = rotate(&a1_id_sk, &evil_vk, control::fold::heads(&v1_log));
    let add_acc = add(
        &a1_id_sk,
        &acc_pk,
        "id-acc",
        TeamRole::Admin,
        vec![rot_evil.id()],
    );
    let mut evil_log = v1_log;
    evil_log.extend([rot_evil, add_acc]);

    let mut acc_m = member(&acc_pk);
    acc_m.role = TeamRole::Admin;
    let mut evil_payload = payload_v1.clone();
    evil_payload.members = vec![a1_m, acc_m];
    evil_payload.members.extend(members_v1[1..].iter().cloned());
    let evil_members = evil_payload.members.clone();
    let evil_snap = crdt::apply_onto(&base_snap, &evil_payload).unwrap();
    let evil_blob =
        envelope::create_team_blob(&evil_members, &evil_snap, &auth(&evil_sk, &evil_log, 2))
            .unwrap();

    // The attacker keeps extending their branch (a re-capture attempt).
    let rot_evil2 = rotate(&a1_id_sk, &evil2_vk, control::fold::heads(&evil_log));
    let mut evil_log_extended = evil_log;
    evil_log_extended.push(rot_evil2);
    let evil_blob_extended = envelope::create_team_blob(
        &evil_members,
        &evil_snap,
        &auth(&evil2_sk, &evil_log_extended, 3),
    )
    .unwrap();

    EclipseFixture {
        anchor,
        a1_secret,
        acc_secret,
        victim_secret,
        vk2_b64,
        blob_v1,
        legit_blob,
        evil_blob,
        evil_blob_extended,
    }
}

// =========================================================================
// RECONCILE DECISION COMPOSITION (#4/#5/#11/#12)
// =========================================================================

use crate::domain::teams::control::op::{ControlOp, ControlOpKind};

/// A signed control op with heads-derived parents, for building composition
/// fixtures without going through the full blob round-trip.
fn op(
    kind: ControlOpKind,
    parents: Vec<control::op::OpHash>,
    sk: &ed25519_dalek::SigningKey,
) -> ControlOp {
    ControlOp::signed(kind, parents, sk)
}

fn add_op(
    pk: &str,
    id: &str,
    role: TeamRole,
    parents: Vec<control::op::OpHash>,
    sk: &ed25519_dalek::SigningKey,
) -> ControlOp {
    op(
        ControlOpKind::AddMember {
            public_key: pk.to_string(),
            signing_identity: id.to_string(),
            role,
        },
        parents,
        sk,
    )
}

/// Assembles a decrypted view from a control log + snapshot; `team_verifying_key`
/// is set to whatever data key the log folds to (a self-consistent blob), unless
/// overridden, so `fork_authority` sees realistic inputs.
fn view(
    control_log: Vec<ControlOp>,
    snapshot: Vec<u8>,
    is_admin: bool,
    vk_override: Option<&str>,
) -> DecryptedTeam {
    let folded = control::fold::resolve(&control_log)
        .state
        .data_key()
        .map(str::to_string)
        .unwrap_or_default();
    DecryptedTeam {
        payload: TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: vec![],
            retired_integrations: vec![],
            name: "T".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: vec![],
            rotation_generation: 0,
        },
        snapshot,
        is_admin,
        is_member: true,
        version: 1,
        team_verifying_key: vk_override.map(str::to_string).unwrap_or(folded),
        team_signing_key: None,
        control_log,
    }
}

mod compaction;
mod decisions;
mod divergence;
mod eclipse;
mod frames;
mod recipients;
mod removals;
mod rotation;
mod signing;
