//! Control-plane authority for teams — the author-signed membership/rotation op-DAG.
//!
//! Separates the **control plane** (who is a member/admin, what the current data key
//! is) from the **data plane** (the age + Loro secret payload, unchanged). Authority
//! lives in a hash-linked DAG of operations, each signed by the acting member's
//! individual signing identity — material a removed admin lacks — instead of the
//! data-plane key chain auto-certified by a shared key (design:
//! `teams-membership-auth.md`, closing defect #4).
//!
//! Phase status: **the SOLE source of team authority, with §5.3 fork resolution**
//! (P2.4 — defect #4 closed to its honest target). The op log is carried in the blob
//! and bound by the team signature (`signed_message` hashes `H(control_log)`), merged
//! across peers ([`fold::union`]), and populated with the genesis self-add and the
//! lifecycle ops. Its parentless genesis op is the control-plane TOFU anchor, pinned
//! at create/join (`trusted_genesis_hash`) and ENFORCED inside
//! [`envelope::decrypt_team_blob`](crate::domain::teams::envelope) (a re-rooted forgery
//! carries a different genesis and is rejected). Decrypt then folds the genesis-anchored
//! log for everything: the current data key is
//! [`fold::resolve`]`(...).state.`[`data_key`](fold::ControlState::data_key) (the key that
//! verifies the payload signature), and `is_admin` / `is_member` are the folded role and
//! membership keyed by the caller's age public key. The data-plane key chain is GONE
//! (`KeyChainEntry`/`verify_key_chain`/`trusted_verifying_key` removed). The fold
//! authorizes each op in its CAUSAL context and resolves conflicting concurrent
//! branches with REMOVE-WINS (a removed member's concurrent ops are invalidated, with
//! cascade; mutual removals resolve by author seniority); the listener derives
//! eviction, the merge signing key, and the fork-authority gate
//! (`listener::fork_authority`) from it — an eclipsed peer re-converges onto the
//! survivor's branch on reconnect, so a capture is transient (§7, C1).
//!
//! The whole fold is now consumed by the non-test build: `decrypt_team_blob` and the
//! listener drive [`fold::resolve`]/[`fold::genesis`]/[`fold::heads`]/[`fold::union`]
//! and `ControlState::`{[`data_key`](fold::ControlState::data_key),
//! [`member`](fold::ControlState::member)} for authority, while [`audit::audit_records`]
//! consumes the attribution read paths — [`ControlState::members`](fold::ControlState::members),
//! [`member_count`](fold::ControlState::member_count), and the
//! `Resolution::{applied, rejected, pending}` fields — to build the §C4 audit trail the
//! listener logs on every authority change.

pub mod audit;
pub mod fold;
pub mod op;

#[cfg(test)]
pub(crate) mod test_support {
    //! Shared test fixtures for the control plane — building a realistic op log so
    //! the fold-authoritative `decrypt_team_blob` (P2.3) can be exercised from the
    //! envelope and listener suites without each re-deriving the producer logic.

    use super::fold;
    use super::op::{ControlOp, ControlOpKind};
    use crate::domain::teams::crypto;
    use crate::domain::teams::model::{TeamMember, TeamRole};

    /// Builds a realistic control log whose fold reproduces `members` (roles keyed by
    /// age public key) and establishes `data_vk` as the current data key — the shape
    /// `decrypt_team_blob` requires after the authority cutover. The first admin is the
    /// founder (a self-signed parentless genesis under a fresh identity); the founder
    /// authors the remaining adds and the final `RotateDataKey`. Non-founder signing
    /// identities are placeholders: these suites assert authority by age public key
    /// (`is_admin`, membership), not signing-identity parity (covered by the service
    /// suite's real-identity tests).
    pub(crate) fn control_log(members: &[TeamMember], data_vk: &str) -> Vec<ControlOp> {
        let founder_idx = members
            .iter()
            .position(|m| m.role == TeamRole::Admin)
            .expect("a team needs at least one admin to author the control log");
        let (founder_sk, founder_vk) = crypto::generate_signing_keypair().unwrap();
        let founder_id = crypto::verifying_key_to_base64(&founder_vk);

        let mut log = vec![ControlOp::signed(
            ControlOpKind::AddMember {
                public_key: members[founder_idx].public_key.clone(),
                signing_identity: founder_id,
                role: TeamRole::Admin,
            },
            vec![],
            &founder_sk,
        )];
        for (i, m) in members.iter().enumerate() {
            if i == founder_idx {
                continue;
            }
            let parents = fold::heads(&log);
            log.push(ControlOp::signed(
                ControlOpKind::AddMember {
                    public_key: m.public_key.clone(),
                    signing_identity: format!("id-{}", m.public_key),
                    role: m.role,
                },
                parents,
                &founder_sk,
            ));
        }
        let parents = fold::heads(&log);
        log.push(ControlOp::signed(
            ControlOpKind::RotateDataKey {
                new_team_vk: data_vk.to_string(),
            },
            parents,
            &founder_sk,
        ));
        log
    }

    /// The hex genesis-op hash of a control log — the value a peer pins as
    /// `trusted_genesis` and that [`decrypt_team_blob`](crate::domain::teams::envelope::decrypt_team_blob)
    /// enforces. Panics if the log has no unique genesis (a test bug).
    pub(crate) fn genesis_hash(log: &[ControlOp]) -> String {
        fold::genesis(log)
            .expect("control log must have a unique genesis")
            .id()
            .to_hex()
    }
}
