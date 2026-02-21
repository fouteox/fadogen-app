//! Typesense download and installation.

use crate::domain::services::ServiceId;

const SERVICE: ServiceId = ServiceId::Typesense;

crate::singleton_download!(platform_specific {
    service: SERVICE,
    install_dir: crate::infrastructure::paths::typesense_binary_dir()?,
    verify_path: crate::infrastructure::paths::typesense_binary_path()?,
    verify_desc: "typesense-server binary",
    executable: true,
    remove_dirs: [
        crate::infrastructure::paths::typesense_binary_dir()?,
        crate::infrastructure::paths::typesense_data_dir()?,
    ],
});
