//! Typesense download and installation.

use crate::domain::services::core::ServiceId;

const SERVICE: ServiceId = ServiceId::Typesense;

crate::singleton_download!(platform_specific {
    service: SERVICE,
    install_dir: crate::infra::paths::typesense_binary_dir()?,
    verify_path: crate::infra::paths::typesense_binary_path()?,
    verify_desc: "typesense-server binary",
    executable: true,
    remove_dirs: [
        crate::infra::paths::typesense_binary_dir()?,
        crate::infra::paths::typesense_data_dir()?,
    ],
});
