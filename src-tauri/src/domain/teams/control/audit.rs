//! Control-plane attribution trail (§C4) — the "expose the author" half of phase P3
//! (`teams-membership-auth.md` §2 C4, §12 P3).
//!
//! Every membership/rotation op is signed by the acting admin's individual identity,
//! so a fold [`Resolution`] can be turned into a per-op audit trail: who authored each
//! op that took effect, and — the security-relevant half — who authored an op the fold
//! rejected (a forged or superseded op that lost the §5.3 fork). The sync listener
//! emits these records when a received frame changes our authority, giving an operator
//! a tamper-evident account of control-plane changes the shared-key key chain could
//! never provide.

use std::collections::BTreeMap;

use super::fold::{RejectReason, Resolution};
use super::op::{ControlOp, OpHash};
use crate::domain::teams::model::TeamRole;

/// One entry in the control-plane attribution trail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuditRecord {
    /// An op that took effect, attributed to its author's signing identity.
    Applied { op: OpHash, author: String },
    /// A signature-valid, parent-known op the fold dropped, with the reason it lost.
    Rejected {
        op: OpHash,
        author: String,
        reason: RejectReason,
    },
    /// An op buffered because part of its ancestry is not yet in the log.
    Pending { op: OpHash, author: String },
    /// The membership the fold resolved to — a compact end-state summary.
    Resolved { members: usize, admins: usize },
}

/// Builds the attribution trail for a resolved control log: one [`AuditRecord`] per
/// applied / rejected / pending op (each attributed to the identity that signed it),
/// followed by a single [`AuditRecord::Resolved`] summary of the folded membership.
///
/// `ops` is the log that was folded into `resolution`; it is indexed by content id so
/// each hash in the resolution is attributed back to its author.
pub fn audit_records(resolution: &Resolution, ops: &[ControlOp]) -> Vec<AuditRecord> {
    let by_id: BTreeMap<OpHash, &ControlOp> = ops.iter().map(|op| (op.id(), op)).collect();
    let author = |op: &OpHash| by_id.get(op).map_or_else(String::new, |o| o.author.clone());

    let mut records = Vec::with_capacity(
        resolution.applied.len() + resolution.rejected.len() + resolution.pending.len() + 1,
    );
    records.extend(resolution.applied.iter().map(|op| AuditRecord::Applied {
        op: *op,
        author: author(op),
    }));
    records.extend(
        resolution
            .rejected
            .iter()
            .map(|(op, reason)| AuditRecord::Rejected {
                op: *op,
                author: author(op),
                reason: *reason,
            }),
    );
    records.extend(resolution.pending.iter().map(|op| AuditRecord::Pending {
        op: *op,
        author: author(op),
    }));
    records.push(AuditRecord::Resolved {
        members: resolution.state.member_count(),
        admins: resolution
            .state
            .members()
            .filter(|m| m.role == TeamRole::Admin)
            .count(),
    });
    records
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::teams::control::fold;
    use crate::domain::teams::control::op::{ControlOp, ControlOpKind};
    use crate::domain::teams::crypto;

    #[test]
    fn audit_records_attribute_applied_rejected_and_summarize() {
        // Genesis: the founder self-adds as admin (the TOFU anchor).
        let (founder_sk, founder_vk) = crypto::generate_signing_keypair().unwrap();
        let founder_id = crypto::verifying_key_to_base64(&founder_vk);
        let genesis = ControlOp::signed(
            ControlOpKind::AddMember {
                public_key: "age-founder".into(),
                signing_identity: founder_id.clone(),
                role: TeamRole::Admin,
            },
            vec![],
            &founder_sk,
        );

        // The founder establishes the initial data key (applied).
        let rotate = ControlOp::signed(
            ControlOpKind::RotateDataKey {
                new_team_vk: "vk1".into(),
            },
            fold::heads(std::slice::from_ref(&genesis)),
            &founder_sk,
        );

        // An outsider (never admitted) forges a rotation — the fold rejects it as
        // Unauthorized, and the trail must attribute it to the outsider's identity.
        let (evil_sk, evil_vk) = crypto::generate_signing_keypair().unwrap();
        let evil_id = crypto::verifying_key_to_base64(&evil_vk);
        let forged = ControlOp::signed(
            ControlOpKind::RotateDataKey {
                new_team_vk: "EVIL".into(),
            },
            fold::heads(&[genesis.clone(), rotate.clone()]),
            &evil_sk,
        );

        let log = vec![genesis.clone(), rotate.clone(), forged.clone()];
        let resolution = fold::resolve(&log);
        let records = audit_records(&resolution, &log);

        assert!(
            records.contains(&AuditRecord::Applied {
                op: genesis.id(),
                author: founder_id.clone(),
            }),
            "genesis must be attributed to the founder"
        );
        assert!(
            records.contains(&AuditRecord::Applied {
                op: rotate.id(),
                author: founder_id,
            }),
            "the data-key rotation must be attributed to the founder"
        );
        assert!(
            records.contains(&AuditRecord::Rejected {
                op: forged.id(),
                author: evil_id,
                reason: RejectReason::Unauthorized,
            }),
            "the forged rotation must be attributed to the outsider with its reject reason"
        );
        assert_eq!(
            records
                .iter()
                .filter(|r| matches!(r, AuditRecord::Resolved { .. }))
                .count(),
            1,
            "exactly one resolved summary"
        );
        assert!(
            records.contains(&AuditRecord::Resolved {
                members: 1,
                admins: 1,
            }),
            "the fold resolves to one member, one admin"
        );
    }
}
