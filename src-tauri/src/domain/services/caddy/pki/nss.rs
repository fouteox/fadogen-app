//! NSS certificate integration for Firefox and Chrome on Linux, which read
//! their own NSS databases rather than the trust store of the system.
//!
//! The databases belong to the user, so writing to them asks nobody anything:
//! each launch brings the ones of a browser installed since up to date.

use super::CA_NAME;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn is_certutil_available() -> bool {
    Command::new("which")
        .arg("certutil")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Where the browsers of a user keep their files.
pub struct Homes {
    pub home: PathBuf,
    /// `XDG_CONFIG_HOME` and `XDG_DATA_HOME`, or their defaults.
    pub config: PathBuf,
    pub data: PathBuf,
}

impl Homes {
    pub fn of_the_user() -> Option<Self> {
        let directory = |name: &str| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        let home = directory("HOME")?;
        Some(Self {
            config: directory("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")),
            data: directory("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share")),
            home,
        })
    }

    /// The database of each Firefox profile. Firefox 147 creates its profiles
    /// under the XDG configuration directory, and keeps the ones it had.
    fn firefox(&self) -> Vec<PathBuf> {
        let snap = self.home.join("snap/firefox/common");
        let flatpak = self.home.join(".var/app/org.mozilla.firefox");
        [
            self.home.join(".mozilla/firefox"),
            self.config.join("mozilla/firefox"),
            snap.join(".mozilla/firefox"),
            snap.join(".config/mozilla/firefox"),
            flatpak.join(".mozilla/firefox"),
            flatpak.join("config/mozilla/firefox"),
        ]
        .iter()
        .filter_map(|profiles| std::fs::read_dir(profiles).ok())
        .flat_map(|entries| entries.flatten().map(|entry| entry.path()))
        .filter(|profile| profile.join("cert9.db").exists())
        .collect()
    }

    /// The database of each Chromium browser, there already or not. Chromium
    /// 146 moved it from `~/.pki` to the XDG data directory, and still uses
    /// the former when it exists.
    fn chromium(&self) -> Vec<PathBuf> {
        let snap = self.home.join("snap/chromium/current");
        let flatpaks = [
            "com.google.Chrome",
            "org.chromium.Chromium",
            "com.brave.Browser",
            "com.microsoft.Edge",
            "com.vivaldi.Vivaldi",
        ]
        .map(|app| self.home.join(".var/app").join(app))
        .into_iter()
        .map(|home| (home.join("data"), home));
        std::iter::once((snap.join(".local/share"), snap))
            .chain(flatpaks)
            .filter(|(_, home)| home.is_dir())
            .chain([(self.data.clone(), self.home.clone())])
            .map(|(data, home)| {
                let former = home.join(".pki/nssdb");
                if former.is_dir() {
                    former
                } else {
                    data.join("pki/nssdb")
                }
            })
            .collect()
    }
}

fn certutil(db: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let output = Command::new("certutil")
        .args(args)
        .arg("-d")
        .arg(format!("sql:{}", db.display()))
        .output()
        .ok()?;
    output.status.success().then_some(output.stdout)
}

/// Whether `db` holds the authority `certificate`, in PEM, under our name.
fn holds(db: &Path, certificate: &str) -> bool {
    let words = |pem: &str| pem.split_whitespace().collect::<String>();
    certutil(db, &["-L", "-n", CA_NAME, "-a"])
        .is_some_and(|held| words(&String::from_utf8_lossy(&held)) == words(certificate))
}

/// Puts the authority at `cert_path` into the database of each browser that
/// lacks it, creating the one a Chromium browser will open, and returns the
/// databases it could not write to.
pub fn install_to_nss(cert_path: &Path, homes: &Homes) -> std::io::Result<Vec<PathBuf>> {
    let certificate = std::fs::read_to_string(cert_path)?;
    let source = cert_path.to_string_lossy();
    let mut refused = Vec::new();
    for db in homes.firefox().into_iter().chain(homes.chromium()) {
        if holds(&db, &certificate) {
            continue;
        }
        let created = db.join("cert9.db").exists()
            || (std::fs::create_dir_all(&db).is_ok()
                && certutil(&db, &["-N", "--empty-password"]).is_some());
        // An authority of an earlier install keeps the name until it goes.
        certutil(&db, &["-D", "-n", CA_NAME]);
        let added =
            created && certutil(&db, &["-A", "-n", CA_NAME, "-t", "C,,", "-i", &source]).is_some();
        if added {
            log::info!("[PKI] Authority added to {}", db.display());
        } else {
            log::warn!("[PKI] Authority not added to {}", db.display());
            refused.push(db);
        }
    }
    Ok(refused)
}

#[cfg(test)]
mod tests;
