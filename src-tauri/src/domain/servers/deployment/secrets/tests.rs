use super::*;
use crate::domain::servers::deployment::shared::DeploymentEnvironment;
use crate::domain::servers::deployment::{
    shared::{DeploymentSite, DeploymentSiteService},
    shared_tests,
};

async fn published(
    secrets: &SiteSecretService,
    team: &str,
    server: &str,
    site: &str,
) -> Result<SecretPublication> {
    secrets
        .publication(team, server, site)
        .await
        .map(|(publication, _)| publication)
}

mod blocked;
mod growth;
mod hosts;
mod issuance;
mod providers;
mod publication;
mod trust;

async fn link_test_app(
    db: &sqlx::SqlitePool,
    key: &str,
    team: &str,
    server: &str,
) -> DeploymentSite {
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), key.to_owned()));
    link_app(&sites, team, server).await
}

async fn link_app(sites: &DeploymentSiteService, team: &str, server: &str) -> DeploymentSite {
    let (site, _) = sites
        .link(
            team,
            server,
            shared_tests::request(),
            DeploymentEnvironment::Production,
            "App".into(),
            None,
        )
        .await
        .unwrap();
    site
}

/// A member's age public key and signing identity, as an invitation pins them.
fn new_member() -> (String, String) {
    let secret = crate::domain::teams::crypto::test_helpers::generate_secret_key();
    let identity = crate::domain::teams::crypto::verifying_key_to_base64(
        &TeamService::signing_keypair_from_secret(&secret)
            .unwrap()
            .verifying_key(),
    );
    (
        crate::domain::identity::service::derive_public_key(&secret).unwrap(),
        identity,
    )
}
