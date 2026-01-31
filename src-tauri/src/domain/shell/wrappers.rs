//! Wrapper scripts installation for PATH integration.

use crate::error::Result;
use std::path::Path;

const PHP_WRAPPER: &str = include_str!("../../../resources/scripts/php-wrapper");
const COMPOSER_WRAPPER: &str = include_str!("../../../resources/scripts/composer-wrapper");
const NODE_WRAPPER: &str = include_str!("../../../resources/scripts/node-wrapper");
const NPM_WRAPPER: &str = include_str!("../../../resources/scripts/npm-wrapper");
const NPX_WRAPPER: &str = include_str!("../../../resources/scripts/npx-wrapper");

fn install_wrapper(bin_dir: &Path, name: &str, content: &str) -> Result<()> {
    let path = bin_dir.join(name);
    std::fs::write(&path, content)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
    }

    Ok(())
}

pub fn install_all_wrappers(bin_dir: &Path) -> Result<()> {
    std::fs::create_dir_all(bin_dir)?;

    let wrappers = [
        ("php", PHP_WRAPPER),
        ("composer", COMPOSER_WRAPPER),
        ("node", NODE_WRAPPER),
        ("npm", NPM_WRAPPER),
        ("npx", NPX_WRAPPER),
    ];

    for (name, content) in wrappers {
        install_wrapper(bin_dir, name, content)?;
    }

    log::info!("[Shell] Installed wrappers to {}", bin_dir.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wrappers_embedded() {
        for wrapper in [PHP_WRAPPER, COMPOSER_WRAPPER, NODE_WRAPPER, NPM_WRAPPER, NPX_WRAPPER] {
            assert!(!wrapper.is_empty());
            assert!(wrapper.starts_with("#!/bin/sh"));
        }
    }
}
