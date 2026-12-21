//! Team business logic service.

use sqlx::SqlitePool;

use super::control::op::{ControlOp, ControlOpKind};
use super::error::{Result, TeamError};
use super::model::{ServerStatus, Team, TeamMember, TeamRole};
use super::{control, crdt, crypto, envelope, repository::TeamRepository, sync};
use crate::domain::identity;

mod backup;
mod history;
mod membership;
mod mutation;
mod persistence;
mod rotation;
mod teams;

/// Service for team business logic.
pub struct TeamService {
    repo: TeamRepository,
    secret_key: Option<String>,
    /// Largest team blob a write that adds records may persist,
    /// [`sync::protocol::TEAM_BLOB_GROWTH_BUDGET_BYTES`] outside tests.
    growth_budget_bytes: usize,
}

/// Result of a blob rebuild: (blob_content, new_version).
pub type BlobUpdate = (String, u64);

/// Size policy of a team blob write (ADR 0024).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SizePolicy {
    /// Persisted whatever its size, so that a member removal, an incident declaration
    /// or a credential rotation is never refused.
    Unrefusable,
    /// A write that adds records to the team, refused past the growth budget.
    GrowthBudget,
}

/// Outcome of removing a member: the new team blob to broadcast, plus a one-shot
/// tombstone blob addressed to the removed member so they can authenticate their
/// own eviction.
pub struct RemovalUpdate {
    pub blob: BlobUpdate,
    pub tombstone: Option<BlobUpdate>,
    /// Signing identity of the removed member, the only peer the tombstone is served to.
    pub removed_signing_identity: String,
}

/// Info needed at startup to subscribe and announce teams via P2P.
pub struct TeamSyncInfo {
    pub trusted_genesis_hash: String,
    pub team_id: String,
    pub topic_id: String,
    pub version: u64,
    pub encrypted_blob: String,
}

/// Ed25519 data key for signing the next team blob (resolved once, then used to sign
/// both the blob and, on removal, the tombstone). `verifying_key` is the new data key
/// when rotating, it is also the `RotateDataKey` target carried into the control log.
struct SigningMaterial {
    signing_key: ed25519_dalek::SigningKey,
    verifying_key: ed25519_dalek::VerifyingKey,
}

/// The RFC 3339 instant `instant` rounded up to the minute, for a message that tells when
/// to try again, or `instant` itself when it does not parse.
fn minute_after(instant: &str) -> String {
    use chrono::Timelike;
    let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(instant) else {
        return instant.to_string();
    };
    let rounded = if parsed.second() == 0 && parsed.nanosecond() == 0 {
        parsed
    } else {
        parsed + chrono::Duration::seconds(60 - i64::from(parsed.second()))
    };
    rounded.format("%Y-%m-%d %H:%M UTC").to_string()
}

impl TeamService {
    /// Creates a new TeamService without a pre-fetched key (for read-only / no-crypto operations).
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            repo: TeamRepository::new(pool),
            secret_key: None,
            growth_budget_bytes: sync::protocol::TEAM_BLOB_GROWTH_BUDGET_BYTES,
        }
    }

    /// Creates a new TeamService with a pre-fetched secret key (avoids repeated keychain lookups).
    pub fn with_key(pool: SqlitePool, secret_key: String) -> Self {
        Self {
            repo: TeamRepository::new(pool),
            secret_key: Some(secret_key),
            growth_budget_bytes: sync::protocol::TEAM_BLOB_GROWTH_BUDGET_BYTES,
        }
    }

    /// Replaces the growth budget, so that a test stands past it without a multi-megabyte
    /// team.
    #[cfg(test)]
    pub(crate) fn with_growth_budget_bytes(mut self, bytes: usize) -> Self {
        self.growth_budget_bytes = bytes;
        self
    }

    fn require_key(&self) -> Result<String> {
        match &self.secret_key {
            Some(k) => Ok(k.clone()),
            None => identity::service::require_private_key()
                .map_err(|e| TeamError::Identity(e.to_string())),
        }
    }

    fn get_my_public_key(&self) -> Result<String> {
        let private_key = self.require_key()?;
        identity::service::derive_public_key(&private_key)
            .map_err(|e| TeamError::Identity(e.to_string()))
    }

    /// The control-plane signing keypair derived from an age private key, the
    /// mnemonic-restorable per-member identity (HKDF seed via
    /// [`identity::service::derive_signing_identity_seed`], then the Ed25519 builder),
    /// so it follows the user across devices. The single derivation point for the
    /// control plane's authoring key; its public half is the pinned
    /// [`TeamMember::signing_identity`].
    pub(crate) fn signing_keypair_from_secret(
        age_secret: &str,
    ) -> Result<ed25519_dalek::SigningKey> {
        let seed = identity::service::derive_signing_identity_seed(age_secret)
            .map_err(|e| TeamError::Identity(e.to_string()))?;
        Ok(crypto::signing_keypair_from_seed(&seed).0)
    }

    /// The current user's control-plane signing keypair (see
    /// [`Self::signing_keypair_from_secret`]).
    fn get_my_signing_keypair(&self) -> Result<ed25519_dalek::SigningKey> {
        Self::signing_keypair_from_secret(&self.require_key()?)
    }
}

#[cfg(test)]
mod tests;
