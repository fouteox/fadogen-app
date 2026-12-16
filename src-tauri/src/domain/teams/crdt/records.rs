use super::*;

/// Reconciles the doc's containers to match `target`: upserts present records,
/// deletes absent ones, and updates `meta`. Only fields that actually changed are
/// written, so no-op mutations add no ops and create no spurious LWW conflicts.
pub(super) fn apply_payload(doc: &LoroDoc, target: &TeamPayload) -> Result<()> {
    let meta = doc.get_map(META);
    set_leaf(&meta, META_NAME, JsonValue::String(target.name.clone()))?;
    set_leaf(&meta, META_DESCRIPTION, to_json(&target.description)?)?;
    set_leaf(&meta, META_TOPIC_ID, to_json(&target.topic_id)?)?;
    apply_rotation_generation(doc, target.rotation_generation)?;

    apply_deployment_sites(&doc.get_map(DEPLOYMENT_SITES), &target.deployment_sites)?;

    append_records(doc, EMISSIONS, &target.site_secret_emissions, |item| {
        &item.id
    })?;
    append_records(doc, INCIDENTS, &target.site_secret_incidents, |item| {
        &item.id
    })?;
    append_records(doc, RETIRED, &target.retired_integrations, |item| &item.id)?;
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

fn append_records<T: Serialize>(
    doc: &LoroDoc,
    root: &str,
    items: &[T],
    id: impl Fn(&T) -> &str,
) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    let parent = doc.get_map(root);
    for item in items {
        append_immutable(&parent, id(item), to_json(item)?)?;
    }
    Ok(())
}

fn retain_keys(parent: &LoroMap, keep: impl Fn(&str) -> bool) -> Result<()> {
    let existing: Vec<String> = parent.keys().map(|k| k.to_string()).collect();
    for key in existing {
        if !keep(&key) {
            parent
                .delete(&key)
                .map_err(|e| TeamError::Crdt(format!("Loro delete failed: {e}")))?;
        }
    }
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

/// Records each server's DNS-01 credentials, additively: a payload that lacks
/// one never drops it, since it may predate its recording. Only the removal of
/// a server drops its credentials.
fn apply_dns01_credentials(parent: &LoroMap, servers: &[Server]) -> Result<()> {
    use std::collections::HashSet;

    let server_ids: HashSet<&str> = servers.iter().map(|s| s.id.as_str()).collect();
    retain_keys(parent, |key| {
        server_ids.contains(key.split('/').next().unwrap_or_default())
    })?;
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

    retain_keys(parent, |key| target_keys.contains(key))?;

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
