use super::{Dns01Error, ErrorArgs, ErrorInfo};
use crate::domain::dns01::derivation::Dns01Refusal;
use crate::domain::dns01::provider::UnservedReason;

impl ErrorInfo for Dns01Error {
    fn error_info(&self) -> (&'static str, &'static str, ErrorArgs) {
        match self {
            Self::Derivation(Dns01Refusal::UnservedHost {
                zone,
                host,
                reason: UnservedReason::NoZoneScopedToken,
            }) => (
                "dns01HostWithoutZoneToken",
                "The zone {{zone}} is hosted by {{host}}, whose API tokens cover a whole project and cannot be limited to one zone",
                ErrorArgs::ZoneHost {
                    zone: zone.clone(),
                    host: host.to_string(),
                },
            ),
            Self::Derivation(Dns01Refusal::UnservedHost {
                zone,
                host,
                reason: UnservedReason::NoModuleInImage,
            }) => (
                "dns01HostWithoutModule",
                "The zone {{zone}} is hosted by {{host}}, for which the production proxy carries no DNS module",
                ErrorArgs::ZoneHost {
                    zone: zone.clone(),
                    host: host.to_string(),
                },
            ),
            Self::Derivation(Dns01Refusal::UnknownHost { zone, nameservers }) => (
                "dns01UnknownHost",
                "The zone {{zone}} is served by unrecognized nameservers: {{nameservers}}",
                ErrorArgs::ZoneNameservers {
                    zone: zone.clone(),
                    nameservers: nameservers.join(", "),
                },
            ),
            Self::Derivation(Dns01Refusal::MixedHosts { zone, nameservers }) => (
                "dns01MixedHosts",
                "The zone {{zone}} is served by nameservers of several hosts: {{nameservers}}",
                ErrorArgs::ZoneNameservers {
                    zone: zone.clone(),
                    nameservers: nameservers.join(", "),
                },
            ),
            Self::Derivation(Dns01Refusal::ResolutionFailed { name, cause }) => (
                "dns01ResolutionFailed",
                "Resolving the nameservers of {{name}} failed: {{detail}}",
                ErrorArgs::NameDetail {
                    name: name.clone(),
                    detail: cause.to_string(),
                },
            ),
            Self::Derivation(Dns01Refusal::ZoneNotFound { hostname }) => (
                "dns01ZoneNotFound",
                "No zone carrying NS records was found for {{name}}",
                ErrorArgs::Name {
                    name: hostname.clone(),
                },
            ),
            Self::TokenMissing { provider, zone } => (
                "dns01TokenMissing",
                "This server holds no {{provider}} DNS-01 token for the zone {{zone}}; deposit one first",
                ErrorArgs::ProviderZone {
                    provider: provider.clone(),
                    zone: zone.clone(),
                },
            ),
            Self::AcmeEmailMissing => (
                "dns01AcmeEmailMissing",
                "DNS-01 needs the ACME email, set it in the settings first",
                ErrorArgs::None {},
            ),
        }
    }
}
