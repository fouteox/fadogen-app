//! Shell scripts installation.

use crate::error::Result;
use std::path::Path;

const SPIN_SH: &str = include_str!("../../../templates/scripts/spin.sh");
const SPIN_FISH: &str = include_str!("../../../templates/scripts/spin.fish");

pub fn install_scripts(scripts_dir: &Path) -> Result<()> {
    std::fs::create_dir_all(scripts_dir)?;

    let scripts = [("spin.sh", SPIN_SH), ("spin.fish", SPIN_FISH)];

    for (name, content) in scripts {
        let path = scripts_dir.join(name);
        std::fs::write(&path, content)?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        }
    }

    log::info!("[Shell] Installed helper scripts to {}", scripts_dir.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_scripts_are_embedded() {
        assert!(!SPIN_SH.is_empty());
        assert!(!SPIN_FISH.is_empty());
        assert!(SPIN_SH.contains("_spin_exec_php_tool"));
        assert!(SPIN_FISH.contains("_spin_exec_php_tool"));
    }
}
