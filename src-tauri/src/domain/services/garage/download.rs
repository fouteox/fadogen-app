//! Garage download and installation.

use crate::domain::services::core::ServiceId;

const SERVICE: ServiceId = ServiceId::Garage;

crate::singleton_download!(platform_specific {
    service: SERVICE,
    remove_dirs: [
        crate::infra::paths::garage_binary_dir()?,
        crate::infra::paths::garage_config_dir()?,
        crate::infra::paths::garage_data_dir()?,
    ],
});
