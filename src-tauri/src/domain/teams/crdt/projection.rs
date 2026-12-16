use super::*;

/// Rebuilds a [`TeamPayload`] from the doc's deep JSON value. Collections are
/// sorted by creation time (then id) for stable, deterministic ordering.
pub(super) fn payload_from_json(json: &JsonValue) -> Result<TeamPayload> {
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

    let mut by_server = std::collections::HashMap::<_, Vec<_>>::new();
    for entry in stored {
        by_server
            .entry(entry.server_id)
            .or_default()
            .push(entry.credential);
    }
    for server in &mut servers {
        let mut credentials = by_server.remove(&server.id).unwrap_or_default();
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
    > = collect_records(json.get(EMISSIONS))?;
    site_secret_emissions.sort_by(|a, b| a.id.cmp(&b.id));
    let mut site_secret_incidents: Vec<
        crate::domain::servers::deployment::secrets::SecretIncident,
    > = collect_records(json.get(INCIDENTS))?;
    site_secret_incidents.sort_by(|a, b| a.id.cmp(&b.id));
    let mut retired_integrations: Vec<crate::domain::teams::model::RetiredIntegration> =
        collect_records(json.get(RETIRED))?;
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
