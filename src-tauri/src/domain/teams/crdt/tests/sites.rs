use super::*;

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
            tunneled: false,
        },
    }
}
