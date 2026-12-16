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

// =============================================================================
// SHALLOW-SNAPSHOT COMPACTION
// =============================================================================

/// Bounds the otherwise-unbounded growth of a long-lived team's blob: every
/// mutation appends ~one op to the Loro history, and a full [`ExportMode::Snapshot`]
/// keeps that history forever. Once the retained history exceeds
/// [`COMPACTION_TRIGGER_CHANGES`] this re-roots the snapshot SHALLOWLY, dropping
/// operations older than a retention window while preserving the exact current
/// state (and the version vector); below the threshold it returns the snapshot
/// unchanged. A single import serves both the (common) measurement and the (rare)
/// compaction, so the under-threshold path is cheap.
///
/// Crucially the compacted snapshot reports the SAME `oplog_vv` as its source
/// (shallow drops history, not the current version). It is signed at the SAME
/// version as the mutation it rides on, whose version bump still propagates it:
/// peers behind adopt it as [`Causality::RemoteNewer`] (and shrink), while an
/// up-to-date peer that already holds this version reads it as
/// [`Causality::Equal`] and keeps its copy.
///
/// A peer whose un-synced edit branched WITHIN the retained window still merges;
/// one staler than the window can no longer be merged (its ops fail to import,
/// see [`merge`]) and must re-onboard. Re-signing is the caller's responsibility:
/// the snapshot bytes change and the envelope signature covers them, so only an
/// admin may persist a compacted blob.
pub fn compact_if_oversized(snapshot: &[u8]) -> Result<Vec<u8>> {
    let doc = LoroDoc::new();
    import(&doc, snapshot)?;
    if doc.len_changes() <= COMPACTION_TRIGGER_CHANGES {
        return Ok(snapshot.to_vec());
    }
    shallow_export(&doc)
}

/// Unconditionally compacts a snapshot to a shallow one (test helper / forced
/// compaction); production uses the threshold-gated [`compact_if_oversized`].
#[cfg(test)]
pub fn compact(snapshot: &[u8]) -> Result<Vec<u8>> {
    let doc = LoroDoc::new();
    import(&doc, snapshot)?;
    shallow_export(&doc)
}

/// Number of changes in a snapshot's retained op history (test/diagnostic).
#[cfg(test)]
pub fn history_len(snapshot: &[u8]) -> Result<usize> {
    let doc = LoroDoc::new();
    import(&doc, snapshot)?;
    Ok(doc.len_changes())
}

/// Whether a snapshot's history has been compacted, i.e. Loro reports it as
/// shallow (test/diagnostic).
#[cfg(test)]
pub fn is_shallow(snapshot: &[u8]) -> Result<bool> {
    let doc = LoroDoc::new();
    import(&doc, snapshot)?;
    Ok(doc.is_shallow())
}

/// Exports `doc` as a shallow snapshot that retains only the
/// [`COMPACTION_CHANGE_WINDOW`] most-recent changes, dropping the older history.
///
/// `travel_change_ancestors` visits changes newest-first (by Lamport), so the
/// first window-many are kept and every older change is dropped WHOLE into
/// `drop_vv`. Dropping whole changes keeps the dropped set ancestor-closed, any
/// ancestor of a dropped change has a strictly lower Lamport, so it is even older
/// and also dropped, so `drop_vv` is a downward-closed version and the shallow
/// export is valid. Counting in changes (not Lamport ops) makes the window a
/// fixed number of MUTATIONS regardless of how many fields each one writes, and a
/// single oversized commit can never collapse the root onto the head.
///
/// Best-effort: if the retained changes span concurrent branches, the cut frontier
/// is multi-headed and Loro re-roots at their common ancestor, retaining more than
/// the window (the blob simply shrinks less, never a correctness issue). When
/// there is at most a window of history the cut is empty and the full history is
/// kept (a harmless no-op).
fn shallow_export(doc: &LoroDoc) -> Result<Vec<u8>> {
    let heads = doc.oplog_frontiers().to_vec();

    // Collect every change (newest-first) as (first-op id, op count).
    let mut changes: Vec<(ID, usize)> = Vec::new();
    doc.travel_change_ancestors(&heads, &mut |c: ChangeMeta| {
        changes.push((c.id, c.len));
        ControlFlow::Continue(())
    })
    .map_err(|e| TeamError::Crdt(format!("Loro change traversal failed: {e}")))?;

    if changes.len() <= COMPACTION_CHANGE_WINDOW {
        // Not enough history to drop a full window, keep everything.
        return export(doc);
    }

    // Drop every change older than the window (skip the window-many newest ones).
    let mut drop_vv = VersionVector::new();
    for (id, len) in changes.into_iter().skip(COMPACTION_CHANGE_WINDOW) {
        let last = ID::new(id.peer, id.counter + len as Counter - 1);
        drop_vv.extend_to_include_last_id(last);
    }

    let cut = doc.vv_to_frontiers(&drop_vv);
    doc.export(ExportMode::shallow_snapshot(&cut))
        .map_err(|e| TeamError::Crdt(format!("Loro shallow export failed: {e}")))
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

/// Reconciles the doc's containers to match `target`: upserts present records,
/// deletes absent ones, and updates `meta`. Only fields that actually changed are
/// written, so no-op mutations add no ops and create no spurious LWW conflicts.
fn apply_payload(doc: &LoroDoc, target: &TeamPayload) -> Result<()> {
    let meta = doc.get_map(META);
    set_leaf(&meta, META_NAME, JsonValue::String(target.name.clone()))?;
    set_leaf(&meta, META_DESCRIPTION, to_json(&target.description)?)?;
    set_leaf(&meta, META_TOPIC_ID, to_json(&target.topic_id)?)?;
    apply_rotation_generation(doc, target.rotation_generation)?;

    apply_deployment_sites(&doc.get_map(DEPLOYMENT_SITES), &target.deployment_sites)?;
    for emission in &target.site_secret_emissions {
        append_immutable(
            &doc.get_map("siteSecretEmissions"),
            &emission.id,
            to_json(emission)?,
        )?;
    }
    for incident in &target.site_secret_incidents {
        append_immutable(
            &doc.get_map("siteSecretIncidents"),
            &incident.id,
            to_json(incident)?,
        )?;
    }
    for retired in &target.retired_integrations {
        append_immutable(
            &doc.get_map("retiredIntegrations"),
            &retired.id,
            to_json(retired)?,
        )?;
    }
    apply_records(&doc.get_map(SERVERS), &target.servers, |s| s.id.as_str())?;
    apply_dns01_credentials(&doc.get_map(DNS01_CREDENTIALS), &target.servers)?;
    apply_records(&doc.get_map(INTEGRATIONS), &target.integrations, |i| {
        i.id.as_str()
    })?;
    apply_records(&doc.get_map(MEMBERS), &target.members, |m| {
        m.public_key.as_str()
    })?;
    Ok(())
}

/// Each credential and its complete causal/exposure record is one atomic leaf.
/// Absence from a stale snapshot never deletes an issuance or an incident.
fn append_immutable(parent: &LoroMap, id: &str, value: JsonValue) -> Result<()> {
    if let Some(existing) = parent.get(id) {
        if existing.get_deep_value().to_json_value() != value {
            return Err(TeamError::Crdt(
                "Cannot rewrite an immutable secret record".into(),
            ));
        }
        return Ok(());
    }
    set_leaf(parent, id, value)
}

/// Site records are retained permanently; only true lifecycle flags are authored
/// after creation. A stale payload cannot clear a removal or delete its evidence.
fn apply_deployment_sites(parent: &LoroMap, sites: &[DeploymentSite]) -> Result<()> {
    for site in sites {
        let child = child_map(parent, &site.id)?;
        for (field, value) in record_object(site)? {
            if matches!(field.as_str(), "removalRequested" | "removed")
                && value == JsonValue::Bool(false)
                && child.get(&field).is_some()
            {
                continue;
            }
            set_leaf(&child, &field, value)?;
        }
    }
    Ok(())
}

/// A DNS-01 credential as stored in [`DNS01_CREDENTIALS`].
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredDns01Credential {
    server_id: String,
    #[serde(flatten)]
    credential: crate::domain::dns01::provider::Dns01Credential,
}

/// Records each server's DNS-01 credentials, additively: a payload that lacks
/// one never drops it, since it may predate its recording. Only the removal of
/// a server drops its credentials.
fn apply_dns01_credentials(parent: &LoroMap, servers: &[Server]) -> Result<()> {
    use std::collections::HashSet;

    let server_ids: HashSet<&str> = servers.iter().map(|s| s.id.as_str()).collect();
    let existing: Vec<String> = parent.keys().map(|k| k.to_string()).collect();
    for key in existing {
        let server_id = key.split('/').next().unwrap_or_default();
        if !server_ids.contains(server_id) {
            parent
                .delete(&key)
                .map_err(|e| TeamError::Crdt(format!("Loro delete failed: {e}")))?;
        }
    }
    for server in servers {
        for credential in &server.dns_providers {
            let key = format!(
                "{}/{}/{}",
                server.id,
                credential.provider.caddy_module(),
                credential.zone
            );
            if parent.get(&key).is_none() {
                let stored = StoredDns01Credential {
                    server_id: server.id.clone(),
                    credential: credential.clone(),
                };
                set_leaf(parent, &key, to_json(&stored)?)?;
            }
        }
    }
    Ok(())
}

/// Advances the rotation-generation counter to `target` by incrementing the
/// **delta** (the counter is op-based, so a removal records an increment that
/// merges additively). Only ever increases it: a stale payload carrying an older
/// generation (e.g. hydrated before a concurrent removal merged in) must not
/// rewind it, so a `target` at or below the current value is a no-op.
fn apply_rotation_generation(doc: &LoroDoc, target: u64) -> Result<()> {
    let counter = doc.get_counter(ROTATION_GENERATION);
    let current = counter.get_value() as u64;
    if target > current {
        counter
            .increment((target - current) as f64)
            .map_err(|e| TeamError::Crdt(format!("Loro counter increment failed: {e}")))?;
    }
    Ok(())
}

/// Upserts each item into `parent` (keyed by `key_of`) and deletes any child no
/// longer present in `items`.
fn apply_records<T: Serialize>(
    parent: &LoroMap,
    items: &[T],
    key_of: impl Fn(&T) -> &str,
) -> Result<()> {
    use std::collections::HashSet;

    let target_keys: HashSet<&str> = items.iter().map(&key_of).collect();

    // Delete records that disappeared from the target.
    let existing: Vec<String> = parent.keys().map(|k| k.to_string()).collect();
    for key in existing {
        if !target_keys.contains(key.as_str()) {
            parent
                .delete(&key)
                .map_err(|e| TeamError::Crdt(format!("Loro delete failed: {e}")))?;
        }
    }

    // Upsert each record onto its (existing or freshly created) child map.
    for item in items {
        let child = child_map(parent, key_of(item))?;
        for (field, value) in record_object(item)? {
            set_leaf(&child, &field, value)?;
        }
    }
    Ok(())
}

/// Returns the existing child map at `key`, or inserts a fresh one. Reusing the
/// existing container is essential: re-inserting would orphan its op history.
fn child_map(parent: &LoroMap, key: &str) -> Result<LoroMap> {
    match parent.get(key) {
        Some(ValueOrContainer::Container(Container::Map(m))) => Ok(m),
        _ => parent
            .insert_container(key, LoroMap::new())
            .map_err(|e| TeamError::Crdt(format!("Loro insert_container failed: {e}"))),
    }
}

/// Sets a leaf only when its value changed, so re-applying an unchanged record
/// produces no ops.
fn set_leaf(map: &LoroMap, key: &str, value: JsonValue) -> Result<()> {
    let target: LoroValue = value.into();
    let current = map.get(key).and_then(|voc| voc.as_value().cloned());
    if current.as_ref() != Some(&target) {
        map.insert(key, target)
            .map_err(|e| TeamError::Crdt(format!("Loro insert failed: {e}")))?;
    }
    Ok(())
}

/// Serializes a record to its camelCase JSON object (matching the serde wire
/// model used on read-back), dropping the derived [`DERIVED_ROTATION`] field so it
/// is never persisted, the per-record status is recomputed from the generations
/// at the IPC boundary.
fn record_object<T: Serialize>(item: &T) -> Result<JsonMap<String, JsonValue>> {
    match serde_json::to_value(item)
        .map_err(|e| TeamError::Crdt(format!("serialize record: {e}")))?
    {
        JsonValue::Object(mut map) => {
            map.remove(DERIVED_ROTATION);
            map.remove(SERVER_DNS01);
            Ok(map)
        }
        _ => Err(TeamError::Crdt(
            "record did not serialize to an object".into(),
        )),
    }
}

fn to_json<T: Serialize>(v: &T) -> Result<JsonValue> {
    serde_json::to_value(v).map_err(|e| TeamError::Crdt(format!("serialize value: {e}")))
}

/// Rebuilds a [`TeamPayload`] from the doc's deep JSON value. Collections are
/// sorted by creation time (then id) for stable, deterministic ordering.
fn payload_from_json(json: &JsonValue) -> Result<TeamPayload> {
    let meta = json.get(META);
    let meta_str = |key: &str| {
        meta.and_then(|m| m.get(key))
            .and_then(JsonValue::as_str)
            .map(str::to_string)
    };
    // The rotation generation is a root counter, surfaced as a number in the deep
    // value; absent (never incremented) means generation 0.
    let rotation_generation = json
        .get(ROTATION_GENERATION)
        .and_then(JsonValue::as_f64)
        .unwrap_or(0.0) as u64;

    let mut servers: Vec<Server> = collect_records(json.get(SERVERS))?;
    servers.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then_with(|| a.id.cmp(&b.id))
    });

    let stored: Vec<StoredDns01Credential> = collect_records(json.get(DNS01_CREDENTIALS))?;
    for server in &mut servers {
        let mut credentials: Vec<_> = stored
            .iter()
            .filter(|c| c.server_id == server.id)
            .map(|c| c.credential.clone())
            .collect();
        credentials.sort_by(|a, b| {
            (a.provider.caddy_module(), &a.zone).cmp(&(b.provider.caddy_module(), &b.zone))
        });
        server.dns_providers = credentials;
    }

    let mut integrations: Vec<Integration> = collect_records(json.get(INTEGRATIONS))?;
    integrations.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then_with(|| a.id.cmp(&b.id))
    });

    let mut members: Vec<TeamMember> = collect_records(json.get(MEMBERS))?;
    members.sort_by(|a, b| {
        a.added_at
            .cmp(&b.added_at)
            .then_with(|| a.public_key.cmp(&b.public_key))
    });

    let mut deployment_sites: Vec<DeploymentSite> = collect_records(json.get(DEPLOYMENT_SITES))?;
    deployment_sites.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then_with(|| a.id.cmp(&b.id))
    });

    let mut site_secret_emissions: Vec<
        crate::domain::servers::deployment::secrets::SecretEmission,
    > = collect_records(json.get("siteSecretEmissions"))?;
    site_secret_emissions.sort_by(|a, b| a.id.cmp(&b.id));
    let mut site_secret_incidents: Vec<
        crate::domain::servers::deployment::secrets::SecretIncident,
    > = collect_records(json.get("siteSecretIncidents"))?;
    site_secret_incidents.sort_by(|a, b| a.id.cmp(&b.id));
    let mut retired_integrations: Vec<crate::domain::teams::model::RetiredIntegration> =
        collect_records(json.get("retiredIntegrations"))?;
    retired_integrations.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(TeamPayload {
        site_secret_emissions,
        site_secret_incidents,
        retired_integrations,
        deployment_sites,
        name: meta_str(META_NAME).unwrap_or_default(),
        description: meta_str(META_DESCRIPTION),
        topic_id: meta_str(META_TOPIC_ID),
        integrations,
        servers,
        members,
        rotation_generation,
    })
}

fn collect_records<T: DeserializeOwned>(node: Option<&JsonValue>) -> Result<Vec<T>> {
    let Some(JsonValue::Object(map)) = node else {
        return Ok(Vec::new());
    };
    map.values()
        .map(|v| {
            serde_json::from_value(v.clone())
                .map_err(|e| TeamError::Crdt(format!("deserialize record: {e}")))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::integrations::model::IntegrationType;
    use crate::domain::teams::model::{ServerStatus, TeamRole};

    fn member(pk: &str, role: TeamRole) -> TeamMember {
        TeamMember {
            public_key: pk.to_string(),
            name: format!("name-{pk}"),
            role,
            added_at: "2025-01-01T00:00:00Z".to_string(),
            signing_identity: format!("id-{pk}"),
        }
    }

    fn server(id: &str, name: &str) -> Server {
        Server {
            id: id.to_string(),
            name: name.to_string(),
            provider: Some(IntegrationType::Hetzner),
            ip: "1.2.3.4".to_string(),
            status: ServerStatus::Ready,
            provider_server_id: Some("srv-1".to_string()),
            integration_id: None,
            provisioning_integration_id: None,
            provider_ssh_key_id: None,
            username: Some("root".to_string()),
            port: Some(22),
            password: None,
            sudo_password: Some("s3cret".to_string()),
            initial_private_key: None,
            initial_agent_public_key: None,
            managed_username: Some("deploy".to_string()),
            managed_private_key: Some("PRIV".to_string()),
            managed_public_key: Some("PUB".to_string()),
            admin_private_key: Some("ADMIN".to_string()),
            admin_public_key: Some("ADMINPUB".to_string()),
            tunnel: None,
            dns_providers: vec![crate::domain::dns01::provider::Dns01Credential {
                provider: crate::domain::dns01::provider::Dns01Provider::Cloudflare,
                zone: "example.com".to_string(),
            }],
            rotated_generation: 0,
            rotation_in_progress: false,
            rotation_error: None,
            previous_initial_public: None,
            previous_managed_public: None,
            previous_admin_public: None,
            rotation: None,
            created_at: format!("2025-01-01T00:00:0{}Z", id.len()),
        }
    }

    fn integration(id: &str, creds: &str) -> Integration {
        Integration {
            id: id.to_string(),
            provider: IntegrationType::Cloudflare,
            credentials: creds.to_string(),
            created_at: "2025-01-01T00:00:00Z".to_string(),
            rotated_generation: 0,
            rotation: None,
        }
    }

    fn payload() -> TeamPayload {
        TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: vec![],
            retired_integrations: vec![],
            name: "Team".to_string(),
            description: Some("desc".to_string()),
            topic_id: Some("abcd".to_string()),
            integrations: vec![integration("i1", "cred-1")],
            servers: vec![server("s1", "Server 1")],
            members: vec![member("age1admin", TeamRole::Admin)],
            rotation_generation: 0,
        }
    }

    /// Merges two snapshots, asserting the result is complete (no shallow gap).
    /// The common case for the non-shallow histories most tests exercise.
    fn merge_complete(local: &[u8], remote: &[u8]) -> Vec<u8> {
        merge(local, remote)
            .unwrap()
            .snapshot()
            .expect("a non-shallow merge is always complete")
    }

    #[test]
    fn retired_integrations_survive_stale_writes_and_refuse_changed_providers() {
        use crate::domain::teams::model::RetiredIntegration;
        let mut current = payload();
        current.retired_integrations.push(RetiredIntegration {
            id: "retired".into(),
            provider: IntegrationType::Hetzner,
        });
        let base = snapshot_from_payload(&current).unwrap();
        let stale = apply_onto(&base, &payload()).unwrap();
        let retained = hydrate(&stale).unwrap().retired_integrations;
        assert_eq!(retained.len(), 1);
        assert_eq!(retained[0].id, "retired");
        assert_eq!(retained[0].provider, IntegrationType::Hetzner);
        current.retired_integrations[0].provider = IntegrationType::Vultr;
        assert!(matches!(apply_onto(&stale, &current),Err(TeamError::Crdt(_))));
    }

    #[test]
    fn identical_zones_belong_to_distinct_servers() {
        let mut team = payload();
        let mut second=server("s2","Second");
        second.dns_providers.push(dns01("second.example.org"));
        team.servers.push(second);
        let snap=snapshot_from_payload(&team).unwrap();
        let servers=hydrate(&snap).unwrap().servers;
        assert_eq!(servers.len(),2);
        assert_eq!(servers[0].dns_providers,vec![dns01("example.com")]);
        assert_eq!(servers[1].dns_providers,vec![dns01("example.com"),dns01("second.example.org")]);
    }
    /// Snapshot → hydrate must reproduce the payload faithfully, secrets and all.
    #[test]
    fn roundtrip_preserves_every_field() {
        let p = payload();
        let snap = snapshot_from_payload(&p).unwrap();
        let back = hydrate(&snap).unwrap();

        assert_eq!(back.name, p.name);
        assert_eq!(back.description, p.description);
        assert_eq!(back.topic_id, p.topic_id);
        assert_eq!(back.servers, p.servers);
        assert_eq!(back.integrations, p.integrations);
        assert_eq!(back.members, p.members);
    }

    /// The rotation GENERATIONS (the source of truth) survive a snapshot
    /// round-trip, the team counter, the per-credential `rotated_generation`, plus
    /// the server `rotation_in_progress` / `rotation_error` hints. The derived
    /// `rotation` status is intentionally NOT persisted (recomputed at the IPC
    /// boundary), so it stays `None` through the CRDT.
    #[test]
    fn roundtrip_preserves_rotation_generations() {
        use crate::domain::teams::model::RotationStatus;
        let mut p = payload();
        p.rotation_generation = 3;
        p.integrations[0].rotated_generation = 2;
        p.servers[0].rotated_generation = 1;
        p.servers[0].rotation_in_progress = true;
        p.servers[0].rotation_error = Some("verify failed".to_string());
        // A derived value set on the input must NOT be persisted.
        p.servers[0].rotation = Some(RotationStatus::Failed);

        let back = hydrate(&snapshot_from_payload(&p).unwrap()).unwrap();
        assert_eq!(back.rotation_generation, 3);
        assert_eq!(back.integrations[0].rotated_generation, 2);
        assert_eq!(back.servers[0].rotated_generation, 1);
        assert!(back.servers[0].rotation_in_progress);
        assert_eq!(
            back.servers[0].rotation_error.as_deref(),
            Some("verify failed")
        );
        assert_eq!(
            back.servers[0].rotation, None,
            "the derived rotation status is never stored in the CRDT"
        );
    }

    /// Concurrent removals on two branches ACCUMULATE the generation counter
    /// (1 + 1 = 2) instead of colliding under LWW, the property that lets a
    /// credential rotated between two concurrent removals re-expose on merge.
    #[test]
    fn concurrent_removals_accumulate_the_generation() {
        let base = snapshot_from_payload(&payload()).unwrap(); // generation 0

        // Branch A: one removal → generation 1.
        let mut pa = hydrate(&base).unwrap();
        pa.rotation_generation += 1;
        let snap_a = apply_onto(&base, &pa).unwrap();

        // Branch B (concurrent): one removal → generation 1.
        let mut pb = hydrate(&base).unwrap();
        pb.rotation_generation += 1;
        let snap_b = apply_onto(&base, &pb).unwrap();

        let merged = hydrate(&merge_complete(&snap_a, &snap_b)).unwrap();
        assert_eq!(
            merged.rotation_generation, 2,
            "two concurrent removals must advance the generation by two"
        );
    }

    /// A nested `ServerTunnel` (object stored as a single Loro value, with its own
    /// Option fields) round-trips faithfully.
    #[test]
    fn roundtrip_preserves_nested_tunnel() {
        use crate::domain::teams::model::ServerTunnel;
        let mut p = payload();
        p.servers[0].tunnel = Some(ServerTunnel {
            integration_id: "i1".to_string(),
            zone_id: "zone".to_string(),
            zone_name: "example.com".to_string(),
            ssh_subdomain: "ssh".to_string(),
            tunnel_id: Some("tid".to_string()),
            tunnel_token: Some("secret-token".to_string()),
            dns_record_id: None,
            previous_tunnel_id: None,
            previous_tunnel_token: None,
        });
        let back = hydrate(&snapshot_from_payload(&p).unwrap()).unwrap();
        assert_eq!(back.servers[0].tunnel, p.servers[0].tunnel);
    }

    /// None scalars round-trip as None (written as a Loro null leaf).
    #[test]
    fn roundtrip_handles_none_scalars() {
        let mut p = payload();
        p.description = None;
        p.topic_id = None;
        let back = hydrate(&snapshot_from_payload(&p).unwrap()).unwrap();
        assert_eq!(back.description, None);
        assert_eq!(back.topic_id, None);
    }

    /// Applying onto an existing snapshot is incremental and faithful.
    #[test]
    fn apply_onto_updates_and_deletes() {
        let base = snapshot_from_payload(&payload()).unwrap();

        let mut target = payload();
        target.name = "Renamed".to_string();
        target.servers.push(server("s2", "Server 2"));
        target.integrations.clear(); // delete i1

        let back = hydrate(&apply_onto(&base, &target).unwrap()).unwrap();
        assert_eq!(back.name, "Renamed");
        assert_eq!(back.servers.len(), 2);
        assert!(back.integrations.is_empty());
    }

    /// RED-first convergence guarantee: two admins concurrently add DIFFERENT
    /// servers from a common base; after exchanging snapshots both adds survive
    /// and both replicas hold identical state. This is the cross-peer lost-update
    /// the migration exists to fix.
    #[test]
    fn concurrent_different_adds_are_not_lost() {
        let base = snapshot_from_payload(&payload()).unwrap();

        // Admin A adds s_a; admin B adds s_b, independently, from `base`.
        let mut ta = hydrate(&base).unwrap();
        ta.servers.push(server("s_a", "From A"));
        let snap_a = apply_onto(&base, &ta).unwrap();

        let mut tb = hydrate(&base).unwrap();
        tb.servers.push(server("s_b", "From B"));
        let snap_b = apply_onto(&base, &tb).unwrap();

        assert_eq!(
            compare(&snap_a, &snap_b).unwrap(),
            Causality::Concurrent,
            "the two edits must be genuinely concurrent"
        );

        // Each side merges the other; both converge with no lost add.
        let merged_a = merge_complete(&snap_a, &snap_b);
        let merged_b = merge_complete(&snap_b, &snap_a);

        let pa = hydrate(&merged_a).unwrap();
        let pb = hydrate(&merged_b).unwrap();

        let ids: std::collections::HashSet<&str> =
            pa.servers.iter().map(|s| s.id.as_str()).collect();
        assert!(ids.contains("s1") && ids.contains("s_a") && ids.contains("s_b"));
        assert_eq!(
            pa.servers, pb.servers,
            "both replicas must converge identically"
        );
    }

    fn dns01(zone: &str) -> crate::domain::dns01::provider::Dns01Credential {
        crate::domain::dns01::provider::Dns01Credential {
            provider: crate::domain::dns01::provider::Dns01Provider::Cloudflare,
            zone: zone.to_string(),
        }
    }

    /// Two admins deposit tokens for different zones of the same server from a
    /// common base: both credentials survive the merge, on both replicas.
    #[test]
    fn concurrent_dns01_credentials_on_one_server_both_survive() {
        let base = snapshot_from_payload(&payload()).unwrap();

        let mut ta = hydrate(&base).unwrap();
        ta.servers[0].dns_providers.push(dns01("example.org"));
        let snap_a = apply_onto(&base, &ta).unwrap();
        let mut tb = hydrate(&base).unwrap();
        tb.servers[0].dns_providers.push(dns01("example.net"));
        let snap_b = apply_onto(&base, &tb).unwrap();
        assert_eq!(compare(&snap_a, &snap_b).unwrap(), Causality::Concurrent);

        let pa = hydrate(&merge_complete(&snap_a, &snap_b)).unwrap();
        let pb = hydrate(&merge_complete(&snap_b, &snap_a)).unwrap();
        assert_eq!(
            pa.servers[0].dns_providers,
            vec![
                dns01("example.com"),
                dns01("example.net"),
                dns01("example.org")
            ]
        );
        assert_eq!(pa.servers, pb.servers, "both replicas converge identically");
    }

    /// A payload hydrated before a credential was recorded never drops it, and
    /// a removed server takes its own credentials with it.
    #[test]
    fn a_stale_payload_keeps_a_credential_and_a_removed_server_drops_its_own() {
        let base = snapshot_from_payload(&payload()).unwrap();
        let mut stale = hydrate(&base).unwrap();
        stale.servers[0].dns_providers.clear();
        stale.servers[0].name = "Renamed".into();
        let kept = apply_onto(&base, &stale).unwrap();
        assert_eq!(
            hydrate(&kept).unwrap().servers[0].dns_providers,
            vec![dns01("example.com")]
        );

        let mut removed = hydrate(&kept).unwrap();
        let server = removed.servers.remove(0);
        let without = apply_onto(&kept, &removed).unwrap();
        let mut again = hydrate(&without).unwrap();
        again.servers.push(Server {
            dns_providers: vec![],
            ..server
        });
        let readded = hydrate(&apply_onto(&without, &again).unwrap()).unwrap();
        assert_eq!(readded.servers[0].dns_providers, vec![]);
    }

    /// Concurrent edits to DIFFERENT scalar fields of the SAME server both
    /// survive the merge (per-field LWW), e.g. a rename racing a status change.
    #[test]
    fn concurrent_different_fields_same_record_both_survive() {
        let base = snapshot_from_payload(&payload()).unwrap();

        let mut ta = hydrate(&base).unwrap();
        ta.servers[0].name = "Renamed".to_string();
        let snap_a = apply_onto(&base, &ta).unwrap();

        let mut tb = hydrate(&base).unwrap();
        tb.servers[0].status = ServerStatus::Failed;
        let snap_b = apply_onto(&base, &tb).unwrap();

        let merged = hydrate(&merge_complete(&snap_a, &snap_b)).unwrap();
        assert_eq!(merged.servers[0].name, "Renamed");
        assert_eq!(merged.servers[0].status, ServerStatus::Failed);
    }

    #[test]
    fn deployment_sites_round_trip_and_concurrent_additions_survive() {
        let base = snapshot_from_payload(&payload()).unwrap();
        let mut a = hydrate(&base).unwrap();
        a.deployment_sites.push(deployment_site("a"));
        let mut b = hydrate(&base).unwrap();
        b.deployment_sites.push(deployment_site("b"));
        let merged = merge_complete(
            &apply_onto(&base, &a).unwrap(),
            &apply_onto(&base, &b).unwrap(),
        );
        let sites = hydrate(&merged).unwrap().deployment_sites;
        assert_eq!(sites, vec![deployment_site("a"), deployment_site("b")]);
    }

    #[test]
    fn deployment_removal_survives_stale_payloads_and_concurrent_team_edits() {
        let mut initial = payload();
        initial.deployment_sites.push(deployment_site("a"));
        let base = snapshot_from_payload(&initial).unwrap();
        let mut removed = initial.clone();
        removed.deployment_sites[0].removal_requested = true;
        removed.deployment_sites[0].removed = true;
        let removed = apply_onto(&base, &removed).unwrap();
        let mut edited = initial.clone();
        edited.name = "Renamed".into();
        let merged = merge_complete(&removed, &apply_onto(&base, &edited).unwrap());
        let merged = apply_onto(&merged, &initial).unwrap();
        assert!(hydrate(&merged).unwrap().deployment_sites[0].removed);
        initial.deployment_sites.clear();
        assert!(
            hydrate(&apply_onto(&merged, &initial).unwrap())
                .unwrap()
                .deployment_sites[0]
                .removed
        );
    }

    #[test]
    fn deployment_configuration_merges_as_a_whole() {
        let mut initial = payload();
        initial.deployment_sites.push(deployment_site("a"));
        let base = snapshot_from_payload(&initial).unwrap();
        let mut a = initial.clone();
        a.deployment_sites[0].configuration.domain = "other.example.com".into();
        let mut b = initial;
        b.deployment_sites[0].configuration.blue_port = 20000;
        let left = apply_onto(&base, &a).unwrap();
        let right = apply_onto(&base, &b).unwrap();
        let merged = hydrate(&merge_complete(&left, &right)).unwrap();
        let config = &merged.deployment_sites[0].configuration;
        assert!(
            config == &a.deployment_sites[0].configuration
                || config == &b.deployment_sites[0].configuration
        );
        assert_eq!(
            merged.deployment_sites,
            hydrate(&merge_complete(&right, &left))
                .unwrap()
                .deployment_sites
        );
    }

    fn deployment_site(id: &str) -> crate::domain::servers::deployment::shared::DeploymentSite {
        use crate::domain::servers::deployment::{
            SiteRequest,
            shared::{DeploymentEnvironment, DeploymentSite},
        };
        DeploymentSite {
            id: id.into(),
            server_id: "server".into(),
            environment: DeploymentEnvironment::Production,
            project_name: "App".into(),
            removal_requested: false,
            removed: false,
            created_at: "2026-09-12T00:00:00Z".into(),
            configuration: SiteRequest {
                id: "app".into(),
                project_id: "local-origin".into(),
                domain: "app.example.com".into(),
                repository: "ghcr.io/acme/app".into(),
                container_port: 8080,
                blue_port: 18080,
                green_port: 18081,
                health_path: "/ready".into(),
                dns01: None,
            },
        }
    }

    /// Import is idempotent: re-merging an already-contained snapshot is a no-op
    /// in causal terms (termination, no version oscillation).
    #[test]
    fn merge_is_idempotent_and_ordered() {
        let base = snapshot_from_payload(&payload()).unwrap();
        let mut t = hydrate(&base).unwrap();
        t.servers.push(server("s2", "S2"));
        let newer = apply_onto(&base, &t).unwrap();

        assert_eq!(compare(&newer, &base).unwrap(), Causality::RemoteContained);
        assert_eq!(compare(&base, &newer).unwrap(), Causality::RemoteNewer);
        assert_eq!(compare(&newer, &newer).unwrap(), Causality::Equal);

        // Merging an older snapshot into a newer one changes nothing.
        let remerged = merge_complete(&newer, &base);
        assert_eq!(compare(&newer, &remerged).unwrap(), Causality::Equal);
    }

    /// Concurrent delete on one side vs. edit on the other converges
    /// deterministically (no panic, no divergence).
    #[test]
    fn concurrent_delete_vs_edit_converges() {
        let base = snapshot_from_payload(&payload()).unwrap();

        let mut ta = hydrate(&base).unwrap();
        ta.servers.clear(); // delete s1
        let snap_a = apply_onto(&base, &ta).unwrap();

        let mut tb = hydrate(&base).unwrap();
        tb.servers[0].name = "Edited".to_string();
        let snap_b = apply_onto(&base, &tb).unwrap();

        let pa = hydrate(&merge_complete(&snap_a, &snap_b)).unwrap();
        let pb = hydrate(&merge_complete(&snap_b, &snap_a)).unwrap();
        assert_eq!(pa.servers, pb.servers, "delete-vs-edit must converge");
    }

    // =========================================================================
    // SHALLOW-SNAPSHOT COMPACTION
    // =========================================================================

    /// Builds a snapshot carrying a tall history: `n` sequential single-field
    /// mutations atop the base payload. Each `apply_onto` runs under a fresh random
    /// peer id, so the changes never coalesce, the history grows by ~one change
    /// (one op) per mutation, enough to drive real shallow compaction.
    fn tall_history(n: usize) -> Vec<u8> {
        let mut snap = snapshot_from_payload(&payload()).unwrap();
        for i in 0..n {
            let mut p = hydrate(&snap).unwrap();
            p.name = format!("rename-{i}");
            snap = apply_onto(&snap, &p).unwrap();
        }
        snap
    }

    /// Compaction is a LOSSLESS re-encoding of the current view: with enough
    /// history it yields a shallow snapshot, yet every field, including the
    /// rotation generation and per-credential `rotated_generation`, survives.
    #[test]
    fn compaction_preserves_the_full_current_view() {
        let mut p = payload();
        p.rotation_generation = 3;
        p.integrations[0].rotated_generation = 2;
        p.servers[0].rotated_generation = 1;
        let mut snap = snapshot_from_payload(&p).unwrap();
        for i in 0..400 {
            let mut cur = hydrate(&snap).unwrap();
            cur.description = Some(format!("edit-{i}"));
            snap = apply_onto(&snap, &cur).unwrap();
        }
        assert!(!is_shallow(&snap).unwrap(), "the source is a full snapshot");

        let shallow = compact(&snap).unwrap();
        assert!(
            is_shallow(&shallow).unwrap(),
            "enough history → compaction drops to a shallow snapshot"
        );

        let before = hydrate(&snap).unwrap();
        let after = hydrate(&shallow).unwrap();
        assert_eq!(after.rotation_generation, 3);
        assert_eq!(after.servers, before.servers);
        assert_eq!(after.integrations, before.integrations);
        assert_eq!(after.members, before.members);
        assert_eq!(after.description, before.description);
        assert_eq!(after.servers[0].rotated_generation, 1);
        assert_eq!(after.integrations[0].rotated_generation, 2);
    }

    /// A compacted snapshot reports the SAME version vector as its source, so an
    /// up-to-date peer reads it as `Equal` (keeps its copy). Compaction never
    /// looks like a regression or a new version to a caught-up peer; it propagates
    /// only when this peer's next mutation builds on the shallow base.
    #[test]
    fn compacted_is_causally_equal_to_its_source() {
        let snap = tall_history(400);
        let shallow = compact(&snap).unwrap();
        assert!(is_shallow(&shallow).unwrap());
        assert_eq!(compare(&snap, &shallow).unwrap(), Causality::Equal);
        assert_eq!(compare(&shallow, &snap).unwrap(), Causality::Equal);
    }

    /// Compaction BOUNDS growth: a long history collapses to roughly the retention
    /// window while the read view is preserved.
    #[test]
    fn compaction_bounds_history_growth() {
        let snap = tall_history(400);
        let grown = history_len(&snap).unwrap();
        assert!(
            grown >= 400,
            "history accrues ~one change per mutation (got {grown})"
        );

        let shallow = compact(&snap).unwrap();
        let kept = history_len(&shallow).unwrap();
        assert!(
            kept < grown,
            "compaction drops old history ({kept} < {grown})"
        );
        assert!(
            kept + 100 <= grown,
            "it drops meaningfully more than the window slack ({kept} + 100 vs {grown})"
        );
        assert_eq!(
            hydrate(&shallow).unwrap().name,
            "rename-399",
            "the current view is intact"
        );
    }

    /// `apply_onto` works on a SHALLOW base and the result stays bounded: mutating
    /// a compacted snapshot appends onto the shallow root rather than resurrecting
    /// the dropped history.
    #[test]
    fn apply_onto_a_shallow_base_stays_bounded() {
        let shallow = compact(&tall_history(400)).unwrap();
        assert!(is_shallow(&shallow).unwrap());
        let kept = history_len(&shallow).unwrap();

        let mut p = hydrate(&shallow).unwrap();
        p.servers.push(server("s2", "Server 2"));
        let next = apply_onto(&shallow, &p).unwrap();

        assert_eq!(hydrate(&next).unwrap().servers.len(), 2);
        assert!(
            is_shallow(&next).unwrap(),
            "the shallow root carries forward"
        );
        assert!(
            history_len(&next).unwrap() <= kept + 3,
            "one mutation atop the shallow root, not a resurrected history"
        );
    }

    /// `compact_if_oversized` is a no-op below the threshold (a short history is
    /// left as a full snapshot) and compacts above it.
    #[test]
    fn compact_if_oversized_respects_the_threshold() {
        let small = snapshot_from_payload(&payload()).unwrap();
        let untouched = compact_if_oversized(&small).unwrap();
        assert!(
            !is_shallow(&untouched).unwrap(),
            "a small history is left uncompacted"
        );
        assert_eq!(untouched, small, "and returned byte-identical");

        let big = tall_history(COMPACTION_TRIGGER_CHANGES + 50);
        let compacted = compact_if_oversized(&big).unwrap();
        assert!(
            is_shallow(&compacted).unwrap(),
            "a history past the threshold is compacted"
        );
        assert_eq!(
            hydrate(&compacted).unwrap().name,
            hydrate(&big).unwrap().name
        );
    }

    /// A peer whose un-synced edit branched WITHIN the retained window still merges
    /// cleanly into a compacted snapshot, the common case (a recently-synced
    /// admin's concurrent edit). It must never fall back to re-onboard.
    #[test]
    fn merge_of_a_branch_within_the_window_is_complete() {
        let shared = tall_history(400);

        // Local compacts; its shallow root sits ~one window below the head.
        let local = compact(&shared).unwrap();
        assert!(is_shallow(&local).unwrap());

        // Both peers branch from the shared head (inside the window) and edit
        // concurrently.
        let mut lp = hydrate(&local).unwrap();
        lp.name = "local-edit".to_string();
        let local2 = apply_onto(&local, &lp).unwrap();

        let mut rp = hydrate(&shared).unwrap();
        rp.servers.push(server("remote-srv", "Remote"));
        let remote = apply_onto(&shared, &rp).unwrap();

        assert_eq!(compare(&local2, &remote).unwrap(), Causality::Concurrent);

        let merged = merge(&local2, &remote)
            .unwrap()
            .snapshot()
            .expect("a branch at the shared head is within the window → mergeable");
        let mp = hydrate(&merged).unwrap();
        assert_eq!(mp.name, "local-edit");
        assert!(mp.servers.iter().any(|s| s.id == "remote-srv"));
    }

    /// Regression (adversarial review): a single BULK commit far wider than the
    /// window must NOT collapse the shallow root onto the head. Because the window
    /// is counted in CHANGES, not Lamport ops, one fat commit is just one change, so
    /// a peer that branched one change below it stays mergeable instead of being
    /// wrongly forced onto the lossy re-onboard path.
    #[test]
    fn a_bulk_head_change_does_not_collapse_the_window() {
        let shared = tall_history(400);

        // One bulk mutation as the HEAD change: 15 servers (~28 leaves each) added
        // in a SINGLE apply_onto, hundreds of ops, but ONE change.
        let mut bulk = hydrate(&shared).unwrap();
        for i in 0..15 {
            bulk.servers.push(server(&format!("bulk-{i}"), "Bulk"));
        }
        let with_bulk = apply_onto(&shared, &bulk).unwrap();
        let shallow = compact(&with_bulk).unwrap();
        assert!(is_shallow(&shallow).unwrap());

        // A peer that branched at `shared`, one change below the bulk head, well
        // within the change window, still merges cleanly.
        let mut rp = hydrate(&shared).unwrap();
        rp.servers.push(server("recent-remote", "Recent"));
        let remote = apply_onto(&shared, &rp).unwrap();
        assert!(
            matches!(merge(&shallow, &remote).unwrap(), MergeOutcome::Merged(_)),
            "a peer one change below a fat head commit must remain mergeable"
        );
    }

    /// A peer staler than the retention window, its edit branched BELOW the
    /// shallow root, can no longer be merged: Loro parks its ops as pending, so
    /// `merge` reports `Incomplete` instead of silently dropping them. This is the
    /// signal that drives the listener's re-onboard fallback.
    #[test]
    fn merge_of_a_branch_below_the_window_is_incomplete() {
        // A long-offline peer that branched early and edited there.
        let early = snapshot_from_payload(&payload()).unwrap();
        let mut stale_p = hydrate(&early).unwrap();
        stale_p.servers.push(server("stale-srv", "Stale"));
        let stale = apply_onto(&early, &stale_p).unwrap();

        // Meanwhile the team advanced far past `early` and compacted, dropping the
        // history the stale edit is concurrent with.
        let mut advanced = early.clone();
        for i in 0..400 {
            let mut p = hydrate(&advanced).unwrap();
            p.description = Some(format!("edit-{i}"));
            advanced = apply_onto(&advanced, &p).unwrap();
        }
        let compacted = compact(&advanced).unwrap();
        assert!(is_shallow(&compacted).unwrap());

        assert_eq!(
            compare(&compacted, &stale).unwrap(),
            Causality::Concurrent,
            "the stale edit is genuinely concurrent with the dropped history"
        );
        assert!(
            matches!(merge(&compacted, &stale).unwrap(), MergeOutcome::Incomplete),
            "below the shallow root → not mergeable, the caller must re-onboard"
        );
    }
}
