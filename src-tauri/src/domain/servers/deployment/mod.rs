//! Exposed, secret-free HTTP sites deployed as two rootless colours.

use super::error::{Result, ServerError};
use crate::domain::units::model::{ContainerUnit, PinnedImage, PublishedPort, RestartPolicy};
use crate::domain::units::quadlet::Quadlet;
use serde::{Deserialize, Serialize};

pub mod secrets;
pub mod service;
pub mod shared;
pub mod workflow;

#[cfg(test)]
pub(crate) mod shared_tests;

#[cfg(test)]
mod integration_tests;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SiteRequest {
    pub id: String,
    pub project_id: String,
    pub domain: String,
    pub repository: String,
    pub container_port: u16,
    pub blue_port: u16,
    pub green_port: u16,
    pub health_path: String,
}

impl SiteRequest {
    pub fn validate(&self) -> Result<()> {
        let label = |value: &str| {
            !value.is_empty()
                && value.len() <= 63
                && value.starts_with(|c: char| c.is_ascii_alphanumeric())
                && value.ends_with(|c: char| c.is_ascii_alphanumeric())
                && value
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        };
        let repository = self
            .repository
            .strip_prefix("ghcr.io/")
            .is_some_and(|path| {
                path.split('/').count() == 2
                    && path.split('/').all(|part| {
                        !part.is_empty()
                            && part.chars().all(|c| {
                                c.is_ascii_lowercase() || c.is_ascii_digit() || "-_.".contains(c)
                            })
                    })
            });
        if !label(&self.id)
            || self.id.len() > 48
            || self.project_id.is_empty()
            || self.domain.len() > 253
            || !self.domain.contains('.')
            || !self.domain.split('.').all(label)
            || !repository
            || self.container_port == 0
            || self.blue_port < 1024
            || self.green_port < 1024
            || self.blue_port == self.green_port
            || !self.health_path.starts_with('/')
            || self.health_path.starts_with("//")
            || self.health_path.len() > 1024
            || !self
                .health_path
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "/-_~.".contains(c))
        {
            return Err(ServerError::InvalidInput("Invalid exposed HTTP site: use a hostname, GHCR owner/repository, distinct unprivileged ports and an application readiness path".into()));
        }
        Ok(())
    }
}

impl SiteRequest {
    pub fn configuration(&self) -> Result<String> {
        self.validate()?;
        let mut units = serde_json::Map::new();
        for (colour, port) in [("blue", self.blue_port), ("green", self.green_port)] {
            let unit = ContainerUnit {
                name: format!("fadogen-{}-{colour}", self.id),
                description: Some(format!("Fadogen site {} ({colour})", self.id)),
                image: PinnedImage::new(&self.repository, "FADOGEN_TAG"),
                container_name: Some(format!("fadogen-{}-{colour}", self.id)),
                pod: None,
                exec: None,
                user: None,
                environment: vec![],
                networks: vec![],
                ports: vec![PublishedPort::loopback_to(port, self.container_port)],
                volumes: vec![],
                restart: Some(RestartPolicy::Always),
                start_timeout_seconds: Some(300),
                stop_timeout_seconds: Some(90),
                install: None,
            };
            let rendered = unit.render().replacen(
                &format!("Image={}:FADOGEN_TAG\n", self.repository),
                "Image=FADOGEN_IMAGE_REFERENCE\n",
                1,
            );
            units.insert(colour.into(), rendered.into());
        }
        Ok(serde_json::json!({"id": self.id, "projectId": self.project_id, "domain": self.domain,
            "repository": self.repository, "ports": {"blue": self.blue_port, "green": self.green_port},
            "healthPath": self.health_path, "units": units}).to_string())
    }
}

#[derive(Debug, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SiteDeployment {
    pub id: String,
    pub domain: String,
    pub active: String,
    pub image: String,
    pub previous_image: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    fn site() -> SiteRequest {
        SiteRequest {
            id: "demo".into(),
            project_id: "project-id".into(),
            domain: "app.example.com".into(),
            repository: "ghcr.io/acme/app".into(),
            container_port: 8080,
            blue_port: 18080,
            green_port: 18081,
            health_path: "/ready".into(),
        }
    }
    #[test]
    fn rejects_unsafe_site_contract_before_ssh() {
        let mut invalid = site();
        invalid.domain = "*.example.com".into();
        assert!(invalid.validate().is_err());
        let mut invalid = site();
        invalid.id = "../other".into();
        assert!(invalid.validate().is_err());
        let mut invalid = site();
        invalid.green_port = invalid.blue_port;
        assert!(invalid.validate().is_err());
        let mut invalid = site();
        invalid.health_path = "//evil.example".into();
        assert!(invalid.validate().is_err());
        let mut invalid = site();
        invalid.repository = "ghcr.io/acme/app:latest".into();
        assert!(invalid.validate().is_err());
    }
    #[test]
    fn emitted_colours_have_isolated_loopback_ports_and_no_boot_or_secret_state() {
        let configuration: serde_json::Value =
            serde_json::from_str(&site().configuration().unwrap()).unwrap();
        for (colour, port) in [("blue", 18080), ("green", 18081)] {
            let unit = configuration["units"][colour].as_str().unwrap();
            assert!(unit.contains(&format!("PublishPort=127.0.0.1:{port}:8080\n")));
            assert!(unit.contains("Image=FADOGEN_IMAGE_REFERENCE\n"));
            assert!(unit.contains("TimeoutStartSec=300\n"));
            assert!(unit.contains("TimeoutStopSec=90\n"));
            assert!(!unit.contains("[Install]"));
            assert!(!unit.contains("Secret="));
            assert!(!unit.contains("Volume="));
            assert!(!unit.contains("Environment="));
        }
    }

    #[test]
    fn supports_explicit_exposed_http_contract() {
        assert!(site().validate().is_ok());
    }
}
