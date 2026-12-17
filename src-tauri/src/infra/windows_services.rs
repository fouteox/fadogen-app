//! Active Windows services, identified by service name rather than display name.

#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Service {
    name: String,
    process_id: u32,
}

/// Like SERVICE_ACTIVE, include paused and pending services as well as running ones.
pub fn running_services() -> wmi::WMIResult<Vec<(u32, String)>> {
    let services: Vec<Service> = wmi::WMIConnection::new()?
        .raw_query("SELECT Name, ProcessId FROM Win32_Service WHERE State <> 'Stopped'")?;
    Ok(services
        .into_iter()
        .map(|service| (service.process_id, service.name))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_listing_includes_the_rpc_service_by_its_stable_name() -> wmi::WMIResult<()> {
        let names = running_services()?;
        assert!(
            names
                .iter()
                .any(|(pid, name)| *pid != 0 && name.eq_ignore_ascii_case("RpcSs"))
        );
        Ok(())
    }
}
