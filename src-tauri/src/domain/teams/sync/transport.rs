//! iroh Endpoint + Router + Gossip setup.

use std::net::{IpAddr, SocketAddr};

use iroh::address_lookup::memory::MemoryLookup;
use iroh::protocol::Router;
use iroh::{Endpoint, SecretKey};
use iroh_gossip::net::Gossip;
use iroh_gossip::ALPN;
use tauri::AppHandle;

use super::super::invite::{self, InviteHandler};
use crate::error::{AppError, Result};
use crate::infrastructure::paths;

const KEYRING_USER: &str = "iroh_secret_key";

/// Interface name prefixes used by Docker/container runtimes and virtual networking.
const VIRTUAL_IFACE_PREFIXES: &[&str] = &[
    "docker", "br-", "veth", "podman", "cni",    // Linux Docker/containers
    "bridge", // macOS Docker Desktop (bridge100, bridge101, ...)
    "vmnet",  // macOS virtualization
];

/// Gets or creates the iroh Ed25519 secret key from the OS keychain.
pub fn get_or_create_secret_key() -> Result<SecretKey> {
    let service = paths::app_identifier()?;
    let entry = keyring::Entry::new(service, KEYRING_USER)
        .map_err(|e| AppError::Keyring(format!("Failed to access keyring: {}", e)))?;

    match entry.get_password() {
        Ok(hex_str) => {
            let bytes = hex::decode(&hex_str)
                .map_err(|e| AppError::Sync(format!("Invalid stored key: {}", e)))?;
            let bytes: [u8; 32] = bytes
                .try_into()
                .map_err(|_| AppError::Sync("Stored key must be 32 bytes".into()))?;
            Ok(SecretKey::from_bytes(&bytes))
        }
        Err(keyring::Error::NoEntry) => {
            let mut bytes = [0u8; 32];
            getrandom::fill(&mut bytes)
                .map_err(|e| AppError::Sync(format!("RNG failed: {}", e)))?;
            let key = SecretKey::from_bytes(&bytes);
            let hex_str = hex::encode(key.to_bytes());
            entry
                .set_password(&hex_str)
                .map_err(|e| AppError::Keyring(format!("Failed to store key: {}", e)))?;
            log::info!("[Sync] Generated new iroh secret key");
            Ok(key)
        }
        Err(e) => Err(AppError::Keyring(format!("Keyring read failed: {}", e))),
    }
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

/// Spawns the iroh transport layer (Endpoint + Gossip + Router + InviteHandler + MemoryLookup).
pub async fn spawn_transport(
    secret_key: SecretKey,
    app: AppHandle,
) -> Result<(Endpoint, Gossip, Router, InviteHandler, MemoryLookup)> {
    let memory_lookup = MemoryLookup::new();
    let mut builder = Endpoint::builder()
        .secret_key(secret_key)
        .address_lookup(memory_lookup.clone());

    let (ipv4, ipv6) = pick_bind_addresses();
    let has_filter = ipv4.is_some() || ipv6.is_some();

    if let Some(addr) = ipv4 {
        builder = builder
            .bind_addr(addr)
            .map_err(|e| AppError::Sync(format!("Invalid bind addr {}: {}", addr, e)))?;
    }
    if let Some(addr) = ipv6 {
        builder = builder
            .bind_addr(addr)
            .map_err(|e| AppError::Sync(format!("Invalid bind addr {}: {}", addr, e)))?;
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
        .map_err(|e| AppError::Sync(format!("Failed to bind endpoint: {}", e)))?;

    // Wait until connected to a relay before proceeding
    endpoint.online().await;

    // Team blobs grow with members/integrations/servers; 64 KB handles realistic teams.
    let gossip = Gossip::builder()
        .max_message_size(65_536)
        .spawn(endpoint.clone());
    let invite_handler = InviteHandler::new(app);

    let router = Router::builder(endpoint.clone())
        .accept(ALPN, gossip.clone())
        .accept(invite::INVITE_ALPN, invite_handler.clone())
        .spawn();

    log::info!("[Sync] Transport started, EndpointId: {}", endpoint.id());

    Ok((endpoint, gossip, router, invite_handler, memory_lookup))
}
