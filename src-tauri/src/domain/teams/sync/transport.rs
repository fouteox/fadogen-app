//! iroh Endpoint + Router + Gossip setup.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use iroh::endpoint::presets;
use iroh::protocol::Router;
use iroh::{Endpoint, SecretKey};
use iroh_gossip::ALPN;
use iroh_gossip::net::Gossip;

use super::super::invite::{self, InviteHandler};
use super::blob_transfer::{BlobServer, TEAM_BLOB_ALPN};
use crate::domain::teams::error::{Result, TeamError};
use crate::infra::keychain;
use crate::shared::event_emitter::EventEmitter;

const KEYRING_KEY: &str = "iroh_secret_key";

/// Interface name prefixes used by Docker/container runtimes and virtual networking.
const VIRTUAL_IFACE_PREFIXES: &[&str] = &[
    "docker", "br-", "veth", "podman", "cni",    // Linux Docker/containers
    "bridge", // macOS Docker Desktop (bridge100, bridge101, ...)
    "vmnet",  // macOS virtualization
];

/// Gets or creates the iroh Ed25519 secret key from the OS keychain.
///
/// The keychain access runs on the blocking thread pool so it never stalls an
/// async runtime worker (it can prompt on macOS / do Secret Service IPC).
pub async fn get_or_create_secret_key() -> Result<SecretKey> {
    tokio::task::spawn_blocking(get_or_create_secret_key_blocking)
        .await
        .map_err(|e| TeamError::Sync(format!("Secret-key task panicked: {e}")))?
}

/// Blocking implementation of [`get_or_create_secret_key`].
fn get_or_create_secret_key_blocking() -> Result<SecretKey> {
    if let Some(hex_str) = keychain::get_credential(KEYRING_KEY)? {
        let bytes = hex::decode(&hex_str)
            .map_err(|e| TeamError::Sync(format!("Invalid stored key: {e}")))?;
        let bytes: [u8; 32] = bytes
            .try_into()
            .map_err(|_| TeamError::Sync("Stored key must be 32 bytes".into()))?;
        return Ok(SecretKey::from_bytes(&bytes));
    }

    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| TeamError::Sync(format!("RNG failed: {e}")))?;
    let key = SecretKey::from_bytes(&bytes);
    let hex_str = hex::encode(key.to_bytes());
    keychain::set_credential(KEYRING_KEY, &hex_str)?;
    log::info!("[Sync] Generated new iroh secret key");
    Ok(key)
}

/// Returns true for IP addresses typically assigned by Docker/container runtimes.
fn is_virtual_address(ip: IpAddr) -> bool {
    match ip {
        // Docker default bridge: 172.17.0.0/16, user-defined bridges: 172.18-31.0.0/16
        IpAddr::V4(v4) => {
            let octets = v4.octets();
            octets[0] == 172 && (17..=31).contains(&octets[1])
        }
        // ULA (fd00::/8): Docker IPv6 overlay networks
        IpAddr::V6(v6) => (v6.segments()[0] & 0xfe00) == 0xfc00,
    }
}

/// Picks one IPv4 and one IPv6 address from real (non-Docker/container) interfaces.
/// Filters by both interface name prefix and IP address range.
/// iroh only allows one bind address per IP family.
fn pick_bind_addresses() -> (Option<SocketAddr>, Option<SocketAddr>) {
    let Ok(interfaces) = if_addrs::get_if_addrs() else {
        return (None, None);
    };

    let mut ipv4 = None;
    let mut ipv6 = None;
    let mut filtered_count = 0u32;

    for iface in &interfaces {
        if iface.is_loopback() {
            continue;
        }

        let is_virtual_name = VIRTUAL_IFACE_PREFIXES
            .iter()
            .any(|prefix| iface.name.starts_with(prefix));

        if is_virtual_name || is_virtual_address(iface.addr.ip()) {
            filtered_count += 1;
            continue;
        }

        match iface.addr.ip() {
            IpAddr::V4(_) if ipv4.is_none() => {
                ipv4 = Some(SocketAddr::new(iface.addr.ip(), 0));
            }
            IpAddr::V6(_) if ipv6.is_none() => {
                ipv6 = Some(SocketAddr::new(iface.addr.ip(), 0));
            }
            _ => {}
        }
    }

    if filtered_count > 0 {
        log::info!(
            "[Sync] Filtered out {} virtual/container network interfaces",
            filtered_count
        );
    }

    (ipv4, ipv6)
}

/// Initial relay-connection wait bound at startup. Connectivity keeps updating
/// asynchronously afterwards via the connectivity watcher, so we never block the
/// whole sync bootstrap on a cold or offline network.
const ONLINE_WAIT: Duration = Duration::from_secs(5);

/// Spawns the iroh transport layer (Endpoint + Gossip + Router + InviteHandler), with
/// `blob_server` answering team blob fetches.
pub async fn spawn_transport(
    secret_key: SecretKey,
    emitter: EventEmitter,
    blob_server: BlobServer,
) -> Result<(Endpoint, Gossip, Router, InviteHandler)> {
    // `presets::N0` pins the rustls crypto provider, registers the n0.computer
    // pkarr publisher + DNS address-lookup services and configures the n0-hosted
    // relays. Peers publish their own `EndpointAddr` and resolve each other by
    // `EndpointId` through discovery, so no manual address hints are needed.
    let mut builder = Endpoint::builder(presets::N0).secret_key(secret_key);

    let (ipv4, ipv6) = pick_bind_addresses();
    let has_filter = ipv4.is_some() || ipv6.is_some();

    if let Some(addr) = ipv4 {
        builder = builder
            .bind_addr(addr)
            .map_err(|e| TeamError::Sync(format!("Invalid bind addr {}: {}", addr, e)))?;
    }
    if let Some(addr) = ipv6 {
        builder = builder
            .bind_addr(addr)
            .map_err(|e| TeamError::Sync(format!("Invalid bind addr {}: {}", addr, e)))?;
    }

    if has_filter {
        log::info!(
            "[Sync] Binding to filtered interfaces: IPv4={}, IPv6={}",
            ipv4.map_or("default".into(), |a| a.to_string()),
            ipv6.map_or("default".into(), |a| a.to_string()),
        );
    }

    let endpoint = builder
        .bind()
        .await
        .map_err(|e| TeamError::Sync(format!("Failed to bind endpoint: {}", e)))?;

    // Give the endpoint a brief window to connect to a relay, but don't let a
    // slow or offline network stall the whole bootstrap — the connectivity
    // watcher reports the real state once it settles.
    if tokio::time::timeout(ONLINE_WAIT, endpoint.online())
        .await
        .is_err()
    {
        log::info!(
            "[Sync] Relay not connected within {}s; continuing, connectivity will update asynchronously",
            ONLINE_WAIT.as_secs()
        );
    }

    // Gossip carries team blob announcements and the personal blob. Team blobs grow
    // with the team, so they travel over their own ALPN instead (ADR 0024).
    let gossip = Gossip::builder()
        .max_message_size(super::protocol::MAX_SYNC_MESSAGE_BYTES)
        .spawn(endpoint.clone());
    let invite_handler = InviteHandler::new(emitter);

    let router = Router::builder(endpoint.clone())
        .accept(ALPN, gossip.clone())
        .accept(invite::INVITE_ALPN, invite_handler.clone())
        .accept(TEAM_BLOB_ALPN, blob_server)
        .spawn();

    log::info!("[Sync] Transport started, EndpointId: {}", endpoint.id());

    Ok((endpoint, gossip, router, invite_handler))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn is_virtual_address_classifies_docker_and_ula_ranges() {
        // Docker default bridge (172.17.0.0/16) and the user-defined bridge
        // range (172.18-31.0.0/16) must be filtered out.
        assert!(is_virtual_address(Ipv4Addr::new(172, 17, 0, 1).into()));
        assert!(is_virtual_address(Ipv4Addr::new(172, 20, 5, 9).into()));
        assert!(is_virtual_address(Ipv4Addr::new(172, 31, 255, 254).into()));
        // IPv6 ULA (fc00::/7) is used by Docker overlays.
        assert!(is_virtual_address(
            "fd12:3456:789a::1".parse::<Ipv6Addr>().unwrap().into()
        ));
        assert!(is_virtual_address(
            "fc00::1".parse::<Ipv6Addr>().unwrap().into()
        ));

        // Real LAN ranges that share a `172.x` prefix but sit outside the
        // Docker block must NOT be filtered.
        assert!(!is_virtual_address(Ipv4Addr::new(172, 16, 0, 1).into()));
        assert!(!is_virtual_address(Ipv4Addr::new(172, 32, 0, 1).into()));
        assert!(!is_virtual_address(Ipv4Addr::new(192, 168, 1, 10).into()));
        assert!(!is_virtual_address(Ipv4Addr::new(10, 0, 0, 1).into()));
        // Global unicast IPv6 (2000::/3) must pass through.
        assert!(!is_virtual_address(
            "2001:db8::1".parse::<Ipv6Addr>().unwrap().into()
        ));
        // Link-local IPv6 (fe80::/10) is not a Docker overlay.
        assert!(!is_virtual_address(
            "fe80::1".parse::<Ipv6Addr>().unwrap().into()
        ));
    }

    /// `get_or_create_secret_key` must persist the generated key in the
    /// keychain and return the exact same bytes on every subsequent call —
    /// otherwise the endpoint identity would rotate on each app restart and
    /// peers couldn't recognize us across sessions.
    #[test]
    fn get_or_create_secret_key_is_idempotent_across_calls() {
        let _lock = crate::infra::keychain::test_support::setup_mock_keychain();

        let first = get_or_create_secret_key_blocking().expect("first call must succeed");
        let second = get_or_create_secret_key_blocking().expect("second call must succeed");

        assert_eq!(
            first.to_bytes(),
            second.to_bytes(),
            "secret key must be stable across calls"
        );

        // The stored credential should be the hex encoding of those bytes.
        let stored = crate::infra::keychain::get_credential(KEYRING_KEY)
            .expect("credential lookup must succeed")
            .expect("credential must be present after first call");
        assert_eq!(stored, hex::encode(first.to_bytes()));
    }
}
