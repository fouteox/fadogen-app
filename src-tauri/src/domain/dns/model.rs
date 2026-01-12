//! DNS domain models (Value Objects).

use serde::{Deserialize, Serialize};

/// DNS Zone - immutable value object representing a DNS zone.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DnsZone {
    /// Provider-specific zone ID.
    pub id: String,
    /// Domain name (e.g., "example.com").
    pub name: String,
}

/// DNS Record - immutable value object representing a DNS record.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DnsRecord {
    /// Provider-specific record ID.
    pub id: String,
    /// Record type (A, AAAA, CNAME, etc.).
    pub record_type: DnsRecordType,
    /// Record name (subdomain or "@" for apex).
    pub name: String,
    /// Record content (IP address, hostname, etc.).
    pub content: String,
    /// TTL in seconds (if supported by provider).
    pub ttl: Option<u32>,
    /// Priority (for MX, SRV records).
    pub priority: Option<i32>,
    /// Whether the record is proxied through Cloudflare (Cloudflare-specific).
    pub proxied: Option<bool>,
}

/// DNS record types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum DnsRecordType {
    A,
    #[serde(rename = "AAAA")]
    Aaaa,
    #[serde(rename = "CNAME")]
    Cname,
    #[serde(rename = "MX")]
    Mx,
    #[serde(rename = "TXT")]
    Txt,
    #[serde(rename = "NS")]
    Ns,
    #[serde(rename = "SRV")]
    Srv,
    #[serde(rename = "CAA")]
    Caa,
    #[serde(rename = "SOA")]
    Soa,
}

impl DnsRecordType {
    /// Returns the string representation of the record type.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::A => "A",
            Self::Aaaa => "AAAA",
            Self::Cname => "CNAME",
            Self::Mx => "MX",
            Self::Txt => "TXT",
            Self::Ns => "NS",
            Self::Srv => "SRV",
            Self::Caa => "CAA",
            Self::Soa => "SOA",
        }
    }

    /// Returns true if this record type is protected (should not be deleted).
    pub fn is_protected(&self) -> bool {
        matches!(self, Self::Ns | Self::Soa)
    }
}

impl std::str::FromStr for DnsRecordType {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_uppercase().as_str() {
            "A" => Ok(Self::A),
            "AAAA" => Ok(Self::Aaaa),
            "CNAME" => Ok(Self::Cname),
            "MX" => Ok(Self::Mx),
            "TXT" => Ok(Self::Txt),
            "NS" => Ok(Self::Ns),
            "SRV" => Ok(Self::Srv),
            "CAA" => Ok(Self::Caa),
            "SOA" => Ok(Self::Soa),
            _ => Err(format!("Unknown DNS record type: {}", s)),
        }
    }
}

/// Filters for listing DNS records.
#[derive(Debug, Default, Clone)]
pub struct RecordFilters {
    /// Filter by record type.
    pub record_type: Option<DnsRecordType>,
    /// Filter by record name.
    pub name: Option<String>,
    /// Filter by record content.
    pub content: Option<String>,
}

/// Request to create a DNS record.
#[derive(Debug, Clone)]
pub struct CreateRecordRequest {
    /// Record type.
    pub record_type: DnsRecordType,
    /// Record name (subdomain or "@" for apex).
    pub name: String,
    /// Record content.
    pub content: String,
    /// TTL in seconds (optional).
    pub ttl: Option<u32>,
    /// Priority (for MX, SRV records).
    pub priority: Option<i32>,
    /// Whether to proxy through Cloudflare (Cloudflare-specific).
    pub proxied: Option<bool>,
}

impl CreateRecordRequest {
    /// Creates a new A record request.
    pub fn a(name: impl Into<String>, ip: impl Into<String>) -> Self {
        Self {
            record_type: DnsRecordType::A,
            name: name.into(),
            content: ip.into(),
            ttl: None,
            priority: None,
            proxied: None,
        }
    }

    /// Creates a new CNAME record request.
    pub fn cname(name: impl Into<String>, target: impl Into<String>) -> Self {
        Self {
            record_type: DnsRecordType::Cname,
            name: name.into(),
            content: target.into(),
            ttl: None,
            priority: None,
            proxied: None,
        }
    }

    /// Creates a new TXT record request.
    pub fn txt(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            record_type: DnsRecordType::Txt,
            name: name.into(),
            content: value.into(),
            ttl: None,
            priority: None,
            proxied: None,
        }
    }

    /// Sets the TTL for the record.
    pub fn with_ttl(mut self, ttl: u32) -> Self {
        self.ttl = Some(ttl);
        self
    }

    /// Sets the priority for MX/SRV records.
    pub fn with_priority(mut self, priority: i32) -> Self {
        self.priority = Some(priority);
        self
    }

    /// Enables Cloudflare proxy for the record.
    pub fn proxied(mut self) -> Self {
        self.proxied = Some(true);
        self
    }
}
