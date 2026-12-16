//! Loro CRDT representation of the team payload.
//!
//! The age/Ed25519 envelope (see [`super::envelope`]) is unchanged; this module
//! owns ONLY the payload representation and the merge. A [`TeamPayload`] is
//! projected into a `LoroDoc` whose root maps give per-record (and, for scalar
//! fields, per-field) last-writer-wins convergence:
//!
//! ```text
//! meta:         { name, description, topicId }            (leaves)
//! servers:      { <uuid>      -> { ...server fields } }
//! integrations: { <uuid>      -> { ...integration fields } }
//! members:      { <publicKey> -> { ...member fields } }
//! dns01Credentials: { <serverId>/<module>/<zone> -> credential }, additive
//! ```
//!
//! The signed blob carries the Loro *snapshot* bytes; merge is
//! [`LoroDoc::import`], which is idempotent and convergent, replacing the
//! former hand-rolled three-way merge + hash tiebreaker. Records are keyed by a
//! stable id (UUID / age public key), so two peers adding *different* records
//! never collide, and editing *different* records never clobbers. Editing the
//! same scalar field of the same record resolves by Loro's LWW (Lamport, then
//! peer id), deterministically and identically on every replica.

use std::cmp::Ordering;
use std::ops::ControlFlow;

use loro::{
    ChangeMeta, Container, Counter, ExportMode, ID, LoroDoc, LoroMap, LoroValue, ToJson,
    ValueOrContainer, VersionVector,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map as JsonMap, Value as JsonValue};

use super::envelope::TeamPayload;
use super::error::{Result, TeamError};
use super::model::{Integration, Server, TeamMember};
use crate::domain::servers::deployment::shared::DeploymentSite;

// Root container keys.
const META: &str = "meta";
const SERVERS: &str = "servers";
const DEPLOYMENT_SITES: &str = "deploymentSites";
const INTEGRATIONS: &str = "integrations";
const MEMBERS: &str = "members";

const EMISSIONS: &str = "siteSecretEmissions";
const INCIDENTS: &str = "siteSecretIncidents";
const RETIRED: &str = "retiredIntegrations";
/// Root **counter** holding the monotonic rotation generation. A counter (not a
/// scalar leaf) so concurrent removals on different devices ACCUMULATE instead of
/// colliding under last-writer-wins, two simultaneous removals advance it by two,
/// which is what makes a credential rotated between them re-expose on merge.
const ROTATION_GENERATION: &str = "rotationGeneration";

// `meta` leaf keys (camelCase, consistent with the serde wire model).
const META_NAME: &str = "name";
const META_DESCRIPTION: &str = "description";
const META_TOPIC_ID: &str = "topicId";

/// Per-record field derived at the IPC boundary, never stored in the CRDT.
const DERIVED_ROTATION: &str = "rotation";

/// Root map of the DNS-01 credentials of every server, keyed by
/// `<serverId>/<module>/<zone>`. A server's `dnsProviders` is stored there
/// rather than as one leaf of its record: a leaf resolves by last writer, so
/// two admins recording different zones concurrently would lose one.
const DNS01_CREDENTIALS: &str = "dns01Credentials";
/// The server field stored apart, in [`DNS01_CREDENTIALS`].
const SERVER_DNS01: &str = "dnsProviders";

/// Retained-history threshold that triggers compaction: once a snapshot carries
/// more than this many changes, [`compact_if_oversized`] re-roots it shallowly.
/// Generous so compaction fires rarely on a healthy team (one mutation ≈ one
/// change), keeping the destructive history drop an uncommon event.
const COMPACTION_TRIGGER_CHANGES: usize = 512;
/// Number of most-recent **changes** a compaction RETAINS as mergeable history.
///
/// Measured in CHANGES (≈ mutations), NOT Loro operations: one mutation commits a
/// single change that may carry many ops (one leaf per written field), so an
/// op-count window would shrink to a handful of mutations on field-heavy edits. A
/// peer whose un-synced edit branched within this many recent mutations still
/// merges cleanly; only a peer staler than the window must re-onboard. Kept below
/// the trigger so compaction actually shrinks the blob.
const COMPACTION_CHANGE_WINDOW: usize = 256;

mod compaction;
mod projection;
mod records;
pub use compaction::compact_if_oversized;
#[cfg(test)]
pub use compaction::{compact, history_len, is_shallow};
use projection::payload_from_json;
use records::apply_payload;
/// A DNS-01 credential as stored in [`DNS01_CREDENTIALS`].
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredDns01Credential {
    server_id: String,
    #[serde(flatten)]
    credential: crate::domain::dns01::provider::Dns01Credential,
}

// =============================================================================
// PUBLIC API
// =============================================================================

/// Creates a fresh CRDT document for an authoring/merge session.
///
/// Each session uses Loro's default *random* per-instance peer id rather than a
/// stable per-device id. This is deliberate: a stable id would resume a peer's
/// op counter from the loaded snapshot, so if this device's stored snapshot ever
/// regressed (e.g. a former admin, demoted, adopts a concurrent remote that
/// lacks an op it once authored), re-authoring under the same id would re-mint a
/// `(peer, counter)` pair already in use elsewhere, and Loro silently drops the
/// collision, causing undetectable divergence. A fresh random id per session
/// makes that impossible (convergence is a CRDT guarantee independent of peer id;
/// the op id only ever breaks LWW ties, deterministically, since it travels with
/// the op). The cost is one extra version-vector entry per mutation; bounding the
/// total snapshot is the job of shallow-snapshot compaction (a separate
/// follow-up), and the op history, not the VV, dominates snapshot size anyway.
fn new_doc() -> LoroDoc {
    LoroDoc::new()
}

/// Builds a fresh snapshot from a payload (initial team creation, tombstone).
pub fn snapshot_from_payload(payload: &TeamPayload) -> Result<Vec<u8>> {
    let doc = new_doc();
    apply_payload(&doc, payload)?;
    doc.commit();
    export(&doc)
}

/// Loads `base_snapshot`, applies `target` onto the SAME doc, and re-exports.
///
/// Mutating the existing doc (rather than rebuilding one from scratch) is what
/// preserves the CRDT op history, so a peer importing the result merges it
/// against its own edits instead of treating it as an unrelated document.
pub fn apply_onto(base_snapshot: &[u8], target: &TeamPayload) -> Result<Vec<u8>> {
    let doc = new_doc();
    import(&doc, base_snapshot)?;
    apply_payload(&doc, target)?;
    doc.commit();
    export(&doc)
}

/// Projects a snapshot back to a [`TeamPayload`] for the read view.
pub fn hydrate(snapshot: &[u8]) -> Result<TeamPayload> {
    let doc = LoroDoc::new();
    import(&doc, snapshot)?;
    payload_from_json(&doc.get_deep_value().to_json_value())
}

/// Outcome of merging two snapshots ([`merge`]).
#[derive(Debug)]
pub enum MergeOutcome {
    /// The remote was fully applied; carries the merged snapshot.
    Merged(Vec<u8>),
    /// The remote carries operations that depend on history a SHALLOW local doc
    /// has dropped (it branched at or below the local shallow root). Loro parks
    /// such ops as *pending* rather than applying them, so signing the doc now
    /// would silently lose the remote's edits. No merged snapshot is produced;
    /// the caller must converge by adopting a deterministic winner instead, see
    /// the sync listener's reconcile.
    Incomplete,
}

impl MergeOutcome {
    /// The merged snapshot, or `None` when the merge was [`MergeOutcome::Incomplete`].
    pub fn snapshot(self) -> Option<Vec<u8>> {
        match self {
            MergeOutcome::Merged(s) => Some(s),
            MergeOutcome::Incomplete => None,
        }
    }
}

/// Merges `remote` into `local`.
///
/// Import is commutative/idempotent, so a fully-applied result is independent of
/// which side is the base. Only an admin (holder of the signing key) ever calls
/// this and then re-signs the result, non-admins never produce unsigned state.
///
/// Returns [`MergeOutcome::Incomplete`] when the remote cannot be fully applied
/// because the local doc is shallow and the remote depends on dropped history
/// (Loro reports those ops as `pending`). A lossy "merge" must never be signed,
/// so the caller falls back to adopting a deterministic winner (re-onboard).
pub fn merge(local_snapshot: &[u8], remote_snapshot: &[u8]) -> Result<MergeOutcome> {
    let doc = new_doc();
    import(&doc, local_snapshot)?;
    // Importing the remote snapshot into a SHALLOW local doc fails when the remote
    // branched below our dropped history: Loro either errors with
    // `ImportUpdatesThatDependsOnOutdatedVersion` (the remote's deps predate our
    // shallow root) or parks the ops as `pending`. Either way the remote's edits
    // cannot be applied, so we must NOT sign a merge that silently omits them,
    // report `Incomplete` and let the caller re-onboard onto a deterministic winner.
    match doc.import(remote_snapshot) {
        Ok(status) if status.pending.is_some() => Ok(MergeOutcome::Incomplete),
        Ok(_) => {
            doc.commit();
            Ok(MergeOutcome::Merged(export(&doc)?))
        }
        Err(loro::LoroError::ImportUpdatesThatDependsOnOutdatedVersion) => {
            Ok(MergeOutcome::Incomplete)
        }
        Err(e) => Err(TeamError::Crdt(format!("Loro import failed: {e}"))),
    }
}

/// Causal relationship of a remote snapshot to the local one, from the two
/// version vectors. Drives the listener's reconcile decision (replacing the old
/// blind `u64` version comparison).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Causality {
    /// Identical histories, keep local, nothing to do.
    Equal,
    /// Remote is strictly contained in local, local already has every remote op.
    RemoteContained,
    /// Remote strictly dominates local, adopt it as-is (it has all our ops).
    RemoteNewer,
    /// Neither dominates, a genuine divergence requiring a merge.
    Concurrent,
}

/// Compares two snapshots by their Loro version vectors.
pub fn compare(local_snapshot: &[u8], remote_snapshot: &[u8]) -> Result<Causality> {
    let local = LoroDoc::new();
    import(&local, local_snapshot)?;
    let remote = LoroDoc::new();
    import(&remote, remote_snapshot)?;

    Ok(match local.oplog_vv().partial_cmp(&remote.oplog_vv()) {
        Some(Ordering::Equal) => Causality::Equal,
        Some(Ordering::Greater) => Causality::RemoteContained,
        Some(Ordering::Less) => Causality::RemoteNewer,
        None => Causality::Concurrent,
    })
}

// =============================================================================
// INTERNALS
// =============================================================================

fn export(doc: &LoroDoc) -> Result<Vec<u8>> {
    doc.export(ExportMode::Snapshot)
        .map_err(|e| TeamError::Crdt(format!("Loro export failed: {e}")))
}

fn import(doc: &LoroDoc, snapshot: &[u8]) -> Result<()> {
    doc.import(snapshot)
        .map(|_| ())
        .map_err(|e| TeamError::Crdt(format!("Loro import failed: {e}")))
}

#[cfg(test)]
mod tests;
