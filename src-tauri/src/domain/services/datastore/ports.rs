//! Port management for datastore services.

use super::model::ServiceType;
use super::repository;
use crate::domain::services::core::port_check;
use crate::domain::services::error::Result;
use serde::Serialize;
use sqlx::SqlitePool;

/// Result of port validation.
#[derive(Debug, Clone, Serialize, specta::Type)]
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

/// The first port from `default_port` up that no installed service holds.
///
/// ALL installed services count, whatever their engine: MySQL and MariaDB
/// both default to 3306. Pure, so the native switch plan settles a port the
/// same way an install does, without reaching the database (ADR 0025).
pub fn next_free_port(default_port: u16, used_ports: &[u16]) -> u16 {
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
    port
}

/// Suggests the next available port for a service type.
/// Starts from the default port and increments until finding an unused one.
pub async fn suggest_port(pool: &SqlitePool, service_type: ServiceType) -> Result<u16> {
    let all_ports = repository::get_all_service_ports(pool).await?;
    let used_ports: Vec<u16> = all_ports.into_iter().map(|(_, port)| port).collect();
    Ok(next_free_port(service_type.default_port(), &used_ports))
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
            if let Some(exclude_id) = exclude_service_id
                && service_id == exclude_id
            {
                continue;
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

/// Finds if a port conflicts with another internal service.
/// Returns the conflicting service ID if found, None if the port is available.
pub async fn find_port_conflict(
    pool: &SqlitePool,
    port: u16,
    exclude_service_id: &str,
) -> Result<Option<String>> {
    let all_ports = repository::get_all_service_ports(pool).await?;
    for (service_id, service_port) in all_ports {
        if service_port == port && service_id != exclude_service_id {
            return Ok(Some(service_id));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_free_port_walks_up_from_the_engine_default() {
        // The default when nothing holds it, the first port above it
        // otherwise — every installed service counts, whatever its engine:
        // MySQL and MariaDB both default to 3306.
        assert_eq!(next_free_port(3306, &[]), 3306);
        assert_eq!(next_free_port(3306, &[3306]), 3307);
        assert_eq!(next_free_port(3306, &[3306, 3307, 3309]), 3308);
        assert_eq!(next_free_port(6379, &[3306]), 6379);
    }
}
