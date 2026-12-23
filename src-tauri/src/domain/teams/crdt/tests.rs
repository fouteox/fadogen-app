use super::*;

mod compaction;
mod merge;
mod records;
mod sites;
use crate::domain::integrations::model::IntegrationType;
use crate::domain::teams::model::{HostAccess, ServerStatus, TeamRole};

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
        sshd_port: 22,
        password: None,
        sudo_password: Some("s3cret".to_string()),
        initial_private_key: None,
        initial_agent_public_key: None,
        host_access: HostAccess::Initial,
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

fn dns01(zone: &str) -> crate::domain::dns01::provider::Dns01Credential {
    crate::domain::dns01::provider::Dns01Credential {
        provider: crate::domain::dns01::provider::Dns01Provider::Cloudflare,
        zone: zone.to_string(),
    }
}
