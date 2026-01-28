//! Port management for datastore services.

use super::model::ServiceType;
use super::repository;
use crate::domain::services::port_check;
use crate::error::Result;
use serde::Serialize;
use sqlx::SqlitePool;

/// Result of port validation.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PortValidation {
    /// Port is available for use.
    Available,
    /// Port is in use by a system process.
    InUseBySystem {
        #[serde(rename = "processName")]
        process_name: String,
        pid: u32,
    },
    /// Port is assigned to another installed service.
    InUseByService {
        #[serde(rename = "serviceId")]
        service_id: String,
    },
}

/// Suggests the next available port for a service type.
/// Starts from the default port and increments until finding an unused one.
/// Checks ALL installed services to avoid conflicts between different service types
/// that share the same default port (e.g., MySQL and MariaDB both default to 3306).
pub async fn suggest_port(pool: &SqlitePool, service_type: ServiceType) -> Result<u16> {
    let default_port = service_type.default_port();
    let all_ports = repository::get_all_service_ports(pool).await?;
    let used_ports: Vec<u16> = all_ports.into_iter().map(|(_, port)| port).collect();

    let mut port = default_port;
    while used_ports.contains(&port) {
        match port.checked_add(1) {
            Some(next) => port = next,
            None => {
                // Wrapped around, use default
                port = default_port;
                break;
            }
        }
    }

    Ok(port)
}

/// Validates a port is available for use.
pub async fn validate_port(
    pool: &SqlitePool,
    port: u16,
    exclude_service_id: Option<&str>,
) -> Result<PortValidation> {
    // Check if assigned to another service
    let all_ports = repository::get_all_service_ports(pool).await?;
    for (service_id, service_port) in all_ports {
        if service_port == port {
            if let Some(exclude_id) = exclude_service_id {
                if service_id == exclude_id {
                    continue;
                }
            }
            return Ok(PortValidation::InUseByService { service_id });
        }
    }

    // Check if in use by system
    if let Ok(Some(user)) = port_check::check_port(port) {
        return Ok(PortValidation::InUseBySystem {
            process_name: user.process_name,
            pid: user.pid,
        });
    }

    Ok(PortValidation::Available)
}

/// Checks if a port can be assigned (not already assigned to another internal service).
///
/// Note: This does NOT check system port usage. A port used by an external process
/// can still be assigned - the service will simply fail to start with a bind error.
pub async fn is_port_assignable(
    pool: &SqlitePool,
    port: u16,
    exclude_service_id: Option<&str>,
) -> Result<bool> {
    let all_ports = repository::get_all_service_ports(pool).await?;
    for (service_id, service_port) in all_ports {
        if service_port == port {
            if let Some(exclude_id) = exclude_service_id {
                if service_id == exclude_id {
                    continue;
                }
            }
            return Ok(false);
        }
    }
    Ok(true)
}
