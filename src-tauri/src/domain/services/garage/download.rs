//! Garage download and installation.

use crate::domain::services::ServiceId;

const SERVICE: ServiceId = ServiceId::Garage;

crate::singleton_download!(platform_specific {
    service: SERVICE,
    install_dir: crate::infrastructure::paths::garage_binary_dir()?,
    verify_path: crate::infrastructure::paths::garage_binary_path()?,
    verify_desc: "garage binary",
    executable: true,
    remove_dirs: [
        crate::infrastructure::paths::garage_binary_dir()?,
        crate::infrastructure::paths::garage_config_dir()?,
        crate::infrastructure::paths::garage_data_dir()?,
    ],
});
