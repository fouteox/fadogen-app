//! Where the native PHP of a version reads its configuration, which the app
//! and the shim both hand to every PHP they run.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The directory PHP scans for the additional ini files of a version whose
/// config directory is `config_dir`. Under macOS and Linux it is that
/// directory itself, away from the binaries, where PHP finds no main
/// php.ini and reads it as one scanned file among the others. Under Windows
/// php.ini sits beside the binaries and is PHP's main file, so the scan
/// covers its `conf.d` alone, which never holds php.ini: scanning the
/// config directory would read php.ini a second time.
pub fn scan_dir_of(config_dir: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        config_dir.join("conf.d")
    }
    #[cfg(not(windows))]
    {
        config_dir.to_path_buf()
    }
}

/// The environment every native PHP of a version runs with. Under Windows
/// `PHPRC` also names the directory of its main php.ini, which PHP searches
/// before the registry, the directory of the binary and the Windows
/// directory, where another PHP installation may have left a php.ini of
/// its own.
pub fn env(config_dir: &Path) -> Vec<(&'static str, OsString)> {
    // PHP reads the scan directory only with its trailing separator.
    let mut scan_dir = scan_dir_of(config_dir).into_os_string();
    scan_dir.push("/");
    let scan = ("PHP_INI_SCAN_DIR", scan_dir);
    #[cfg(windows)]
    {
        vec![scan, ("PHPRC", config_dir.as_os_str().to_os_string())]
    }
    #[cfg(not(windows))]
    {
        vec![scan]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scan_of_a_native_php_never_reads_its_main_php_ini_again() {
        // Under Windows PHP finds php.ini beside its binaries as its main
        // file, and PHPRC names that directory first: a scan of the same
        // directory would load every extension twice, issue #490.
        let config_dir = Path::new("/data/bin/php84");
        let env: std::collections::HashMap<_, _> = env(config_dir).into_iter().collect();
        let scan = env.get("PHP_INI_SCAN_DIR").expect("a scan directory");
        #[cfg(windows)]
        {
            assert_eq!(scan, &OsString::from("/data/bin/php84\\conf.d/"));
            assert_eq!(env.get("PHPRC"), Some(&OsString::from("/data/bin/php84")));
        }
        #[cfg(not(windows))]
        {
            assert_eq!(scan, &OsString::from("/data/bin/php84/"));
            assert_eq!(env.get("PHPRC"), None);
        }
    }
}
