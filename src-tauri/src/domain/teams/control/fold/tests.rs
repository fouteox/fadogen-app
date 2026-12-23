use super::*;
use crate::domain::teams::crypto;
use crate::domain::teams::model::TeamMember;

/// A deterministic signing identity from a seed byte, stands in for the
/// per-member key P0 derives from the age key. Returns (secret, base64 vk).
fn identity(seed: u8) -> (ed25519_dalek::SigningKey, String) {
    let (sk, vk) = crypto::signing_keypair_from_seed(&[seed; 32]);
    (sk, crypto::verifying_key_to_base64(&vk))
}

/// The genesis op: a founder self-adds as admin (parentless, self-signed).
fn genesis(founder_sk: &ed25519_dalek::SigningKey, founder_id: &str, pk: &str) -> ControlOp {
    ControlOp::signed(
        ControlOpKind::AddMember {
            public_key: pk.to_string(),
            signing_identity: founder_id.to_string(),
            role: TeamRole::Admin,
        },
        vec![],
        founder_sk,
    )
}

fn add(
    author_sk: &ed25519_dalek::SigningKey,
    parents: Vec<OpHash>,
    pk: &str,
    id: &str,
    role: TeamRole,
) -> ControlOp {
    ControlOp::signed(
        ControlOpKind::AddMember {
            public_key: pk.to_string(),
            signing_identity: id.to_string(),
            role,
        },
        parents,
        author_sk,
    )
}

fn rotate(author_sk: &ed25519_dalek::SigningKey, parents: Vec<OpHash>, vk: &str) -> ControlOp {
    ControlOp::signed(
        ControlOpKind::RotateDataKey {
            new_team_vk: vk.to_string(),
        },
        parents,
        author_sk,
    )
}

fn team_member(pk: &str, role: TeamRole, signing_identity: &str) -> TeamMember {
    TeamMember {
        public_key: pk.to_string(),
        name: format!("name-{pk}"),
        role,
        added_at: "2025-01-01T00:00:00Z".to_string(),
        signing_identity: signing_identity.to_string(),
    }
}

/// Asserts the folded authority matches the data-plane member set on the
/// authority-relevant projection (public key → role + signing identity). The
/// descriptive `name`/`added_at` are data-plane only and intentionally ignored.
fn assert_parity(state: &ControlState, members: &[TeamMember]) {
    assert_eq!(
        state.member_count(),
        members.len(),
        "member counts must match"
    );
    for m in members {
        let resolved = state
            .member(&m.public_key)
            .unwrap_or_else(|| panic!("member {} missing from the fold", m.public_key));
        assert_eq!(resolved.role, m.role, "role parity for {}", m.public_key);
        assert_eq!(
            resolved.signing_identity, m.signing_identity,
            "identity parity for {}",
            m.public_key
        );
    }

    // The iterator view exposes exactly the same set of public keys.
    let folded_keys: std::collections::BTreeSet<&str> =
        state.members().map(|m| m.public_key.as_str()).collect();
    let data_keys: std::collections::BTreeSet<&str> =
        members.iter().map(|m| m.public_key.as_str()).collect();
    assert_eq!(
        folded_keys, data_keys,
        "the member iterator matches the set"
    );
}

fn remove(author_sk: &ed25519_dalek::SigningKey, parents: Vec<OpHash>, pk: &str) -> ControlOp {
    ControlOp::signed(
        ControlOpKind::RemoveMember {
            public_key: pk.to_string(),
        },
        parents,
        author_sk,
    )
}

/// Ends the admin role of `pk`, who stays a member.
fn demote(author_sk: &ed25519_dalek::SigningKey, parents: Vec<OpHash>, pk: &str) -> ControlOp {
    ControlOp::signed(
        ControlOpKind::ChangeRole {
            public_key: pk.to_string(),
            role: TeamRole::Member,
        },
        parents,
        author_sk,
    )
}

fn is_rejected(resolution: &Resolution, op: &ControlOp, why: RejectReason) -> bool {
    resolution.rejected.contains(&(op.id(), why))
}

mod delivery;
mod membership;
mod removals;
mod seniority;
