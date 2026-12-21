//! Secret-free HTTP sites deployed as two rootless colours, either exposed
//! on the server's public ports or served through its Cloudflare tunnel.

use super::error::{Result, ServerError};
use crate::domain::dns01::binding::{SiteDns01, tls_policy};
use crate::domain::dns01::provider::normalize_zone;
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

/// The port of the production proxy's plain HTTP listener for tunneled
/// sites. The firewall never opens it: only the server's own connector,
/// reaching the host through `host.containers.internal`, gets there.
pub const TUNNEL_HTTP_PORT: u16 = 10080;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SiteRequest {
    pub id: String,
    pub project_id: String,
    pub domain: String,
    pub repository: String,
    pub container_port: u16,
    /// The blue colour's host port. For a preview environment, the first
    /// port of the inclusive range its pull request previews take, two by
    /// two.
    pub blue_port: u16,
    /// The green colour's host port. For a preview environment, the last
    /// port of that range.
    pub green_port: u16,
    pub health_path: String,
    /// The DNS-01 binding derived when the site was linked, never supplied
    /// by the request. `None` leaves ACME to Caddy's defaults.
    #[serde(default)]
    pub dns01: Option<SiteDns01>,
    /// Whether the site is served through the server's Cloudflare tunnel,
    /// derived from the server when the site is linked, never supplied by
    /// the request. A tunneled site takes no certificate: TLS ends at
    /// Cloudflare's edge.
    #[serde(default)]
    pub tunneled: bool,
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
            || [self.blue_port, self.green_port].contains(&TUNNEL_HTTP_PORT)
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
        if self.tunneled && self.dns01.is_some() {
            return Err(ServerError::InvalidInput(
                "A tunneled site takes no certificate: Cloudflare's edge ends its TLS".into(),
            ));
        }
        if let Some(dns01) = &self.dns01 {
            let zone = normalize_zone(&dns01.zone).filter(|zone| *zone == dns01.zone);
            let served = zone.is_some_and(|zone| {
                self.domain == zone || self.domain.ends_with(&format!(".{zone}"))
            });
            let email = &dns01.acme_email;
            // One `@`, a local part, and a domain of valid DNS labels.
            let usable_email = email.len() <= 254
                && email.chars().all(|c| c.is_ascii_graphic())
                && email.split_once('@').is_some_and(|(local, domain)| {
                    !local.is_empty()
                        && !domain.contains('@')
                        && !domain.ends_with('.')
                        && normalize_zone(domain).is_some()
                });
            if !served || !usable_email {
                return Err(ServerError::InvalidInput(
                    "Invalid DNS-01 binding: its zone must serve the site's hostname, and its ACME email must be an address".into(),
                ));
            }
        }
        Ok(())
    }
}

/// The most previews a preview environment runs at once, each taking two
/// host ports.
pub const MAX_PREVIEWS: u16 = 50;

/// A preview's pull request number is at most six digits, so that its
/// instance identity, `<site>-pr-<number>`, stays a site identifier.
const PREVIEW_PREFIX_LENGTH: usize = "pr-999999.".len();

impl SiteRequest {
    /// A preview environment's request: a base domain under which each pull
    /// request is served as `pr-<number>.<domain>`, and a host port range of
    /// two ports per preview. It takes no certificate binding of its own nor
    /// a tunnel: Caddy issues each preview's certificate when its route loads.
    pub fn validate_preview(&self) -> Result<()> {
        self.validate()?;
        let range = self.preview_ports();
        // The range is inclusive: it holds one port more than its span.
        let ports = self
            .green_port
            .checked_sub(self.blue_port)
            .map_or(0, |span| span + 1);
        if !(2..=MAX_PREVIEWS * 2).contains(&ports)
            || range.contains(&TUNNEL_HTTP_PORT)
            || self.domain.len() + PREVIEW_PREFIX_LENGTH > 253
            || self.dns01.is_some()
            || self.tunneled
        {
            return Err(ServerError::InvalidInput(format!(
                "Invalid preview environment: give a domain whose wildcard points to this server, and a range of 2 to {} host ports",
                MAX_PREVIEWS * 2
            )));
        }
        Ok(())
    }

    /// The host ports a preview environment's previews take.
    pub fn preview_ports(&self) -> std::ops::RangeInclusive<u16> {
        self.blue_port..=self.green_port
    }

    /// The template the server derives each pull request's preview from:
    /// its Units name the site `FADOGEN_SITE_ID` and publish
    /// `FADOGEN_HOST_PORT`, which the server replaces with the preview's own.
    pub fn preview_configuration(&self) -> Result<String> {
        self.validate_preview()?;
        let mut units = serde_json::Map::new();
        for colour in ["blue", "green"] {
            let unit = self
                .unit("FADOGEN_SITE_ID", colour, self.blue_port)
                .replacen(
                    &format!("PublishPort=127.0.0.1:{}:", self.blue_port),
                    "PublishPort=127.0.0.1:FADOGEN_HOST_PORT:",
                    1,
                );
            units.insert(colour.into(), unit.into());
        }
        Ok(
            serde_json::json!({"id": self.id, "projectId": self.project_id, "domain": self.domain,
            "repository": self.repository, "previewPorts": [self.blue_port, self.green_port],
            "healthPath": self.health_path, "units": units})
            .to_string(),
        )
    }

    fn unit(&self, id: &str, colour: &str, port: u16) -> String {
        let unit = ContainerUnit {
            name: format!("fadogen-{id}-{colour}"),
            description: Some(format!("Fadogen site {id} ({colour})")),
            image: PinnedImage::new(&self.repository, "FADOGEN_TAG"),
            container_name: Some(format!("fadogen-{id}-{colour}")),
            pod: None,
            exec: None,
            working_dir: None,
            user: None,
            environment: vec![],
            networks: vec![],
            ports: vec![PublishedPort::loopback_to(port, self.container_port)],
            volumes: vec![],
            secrets: vec![],
            restart: Some(RestartPolicy::Always),
            start_timeout_seconds: Some(300),
            stop_timeout_seconds: Some(90),
            install: None,
        };
        unit.render().replacen(
            &format!("Image={}:FADOGEN_TAG\n", self.repository),
            "Image=FADOGEN_IMAGE_REFERENCE\n",
            1,
        )
    }

    pub fn configuration(&self) -> Result<String> {
        self.validate()?;
        let mut units = serde_json::Map::new();
        for (colour, port) in [("blue", self.blue_port), ("green", self.green_port)] {
            units.insert(colour.into(), self.unit(&self.id, colour, port).into());
        }
        let mut configuration = serde_json::json!({"id": self.id, "projectId": self.project_id, "domain": self.domain,
            "repository": self.repository, "ports": {"blue": self.blue_port, "green": self.green_port},
            "healthPath": self.health_path, "units": units});
        // The server's renderer loads this policy once the site's route is published.
        if let Some(dns01) = &self.dns01 {
            configuration["tls"] = tls_policy(&self.domain, dns01);
        }
        // The server's renderer routes this site on its tunnel listener.
        if self.tunneled {
            configuration["tunneled"] = true.into();
        }
        Ok(configuration.to_string())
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
    use crate::domain::dns01::provider::Dns01Provider;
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
            dns01: None,
            tunneled: false,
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
        let mut invalid = site();
        invalid.green_port = TUNNEL_HTTP_PORT;
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn a_tunneled_site_is_marked_for_the_tunnel_listener_and_takes_no_certificate() {
        let tunneled = SiteRequest {
            tunneled: true,
            ..site()
        };
        let mut configuration: serde_json::Value =
            serde_json::from_str(&tunneled.configuration().unwrap()).unwrap();
        assert_eq!(
            configuration.as_object_mut().unwrap().remove("tunneled"),
            Some(true.into())
        );
        let exposed: serde_json::Value =
            serde_json::from_str(include_str!("testdata/site-configuration.json")).unwrap();
        assert_eq!(configuration, exposed);
        let bound = SiteRequest {
            tunneled: true,
            ..bound("example.com")
        };
        assert!(bound.validate().is_err());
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

    fn preview() -> SiteRequest {
        SiteRequest {
            domain: "preview.example.com".into(),
            blue_port: 19000,
            green_port: 19009,
            ..site()
        }
    }

    #[test]
    fn a_preview_template_names_its_site_and_port_for_the_server() {
        let configuration: serde_json::Value =
            serde_json::from_str(&preview().preview_configuration().unwrap()).unwrap();
        assert_eq!(
            configuration["previewPorts"],
            serde_json::json!([19000, 19009])
        );
        assert!(configuration.get("ports").is_none());
        for colour in ["blue", "green"] {
            let unit = configuration["units"][colour].as_str().unwrap();
            assert!(unit.contains(&format!("ContainerName=fadogen-FADOGEN_SITE_ID-{colour}\n")));
            assert!(unit.contains("PublishPort=127.0.0.1:FADOGEN_HOST_PORT:8080\n"));
            assert!(unit.contains("Image=FADOGEN_IMAGE_REFERENCE\n"));
            assert!(!unit.contains("19000"));
        }
    }

    #[test]
    fn a_preview_range_holds_two_ports_per_preview_and_takes_nothing_else() {
        assert!(preview().validate_preview().is_ok());
        // The widest range the server accepts: MAX_PREVIEWS pairs, inclusive.
        let widest = SiteRequest {
            green_port: 19000 + MAX_PREVIEWS * 2 - 1,
            ..preview()
        };
        assert!(widest.validate_preview().is_ok());
        for (blue, green) in [
            (19000, 19000),
            (19001, 19000),
            (19000, 19000 + MAX_PREVIEWS * 2),
            (10079, 10090),
        ] {
            let invalid = SiteRequest {
                blue_port: blue,
                green_port: green,
                ..preview()
            };
            assert!(invalid.validate_preview().is_err(), "{blue}-{green}");
        }
        let tunneled = SiteRequest {
            tunneled: true,
            ..preview()
        };
        assert!(tunneled.validate_preview().is_err());
        let long = SiteRequest {
            domain: format!("{}.example.com", vec!["a".repeat(60); 4].join(".")),
            ..preview()
        };
        assert!(long.validate_preview().is_err());
    }

    #[test]
    fn supports_explicit_exposed_http_contract() {
        assert!(site().validate().is_ok());
    }

    fn bound(zone: &str) -> SiteRequest {
        SiteRequest {
            dns01: Some(SiteDns01 {
                provider: Dns01Provider::Cloudflare,
                zone: zone.into(),
                acme_email: "ops@example.com".into(),
            }),
            ..site()
        }
    }

    #[test]
    fn a_site_without_dns01_renders_the_configuration_it_always_did() {
        assert_eq!(
            site().configuration().unwrap(),
            include_str!("testdata/site-configuration.json")
        );
    }

    #[test]
    fn a_site_bound_to_dns01_adds_its_policy_and_nothing_else() {
        let site = bound("example.com");
        let mut configuration: serde_json::Value =
            serde_json::from_str(&site.configuration().unwrap()).unwrap();
        let policy = configuration
            .as_object_mut()
            .unwrap()
            .remove("tls")
            .expect("the policy");
        assert_eq!(
            policy,
            tls_policy(&site.domain, site.dns01.as_ref().unwrap())
        );
        let unbound: serde_json::Value =
            serde_json::from_str(include_str!("testdata/site-configuration.json")).unwrap();
        assert_eq!(configuration, unbound);
    }

    #[test]
    fn a_dns01_binding_serves_its_zone_or_the_apex_itself() {
        assert!(bound("example.com").validate().is_ok());
        assert!(bound("app.example.com").validate().is_ok());
        for zone in [
            "example.org",
            "ple.com",
            "Example.com",
            "com",
            "x.app.example.com",
        ] {
            assert!(bound(zone).validate().is_err(), "{zone}");
        }
    }

    #[test]
    fn a_dns01_binding_accepts_an_address() {
        for email in [
            "ops@example.com",
            "ops+tls@sub.example.co.uk",
            "Ops@Example.COM",
        ] {
            let mut site = bound("example.com");
            site.dns01.as_mut().unwrap().acme_email = email.into();
            assert!(site.validate().is_ok(), "{email:?}");
        }
    }

    #[test]
    fn a_dns01_binding_carries_a_usable_email() {
        for email in [
            "",
            "ops",
            "ops@example.com\n",
            "ops @example.com",
            "ops@.com",
            "ops@example.com@extra",
            "ops@com",
            "ops@-example.com",
            "ops@exa..mple.com",
            "@example.com",
        ] {
            let mut site = bound("example.com");
            site.dns01.as_mut().unwrap().acme_email = email.into();
            assert!(site.validate().is_err(), "{email:?}");
        }
    }
}
