//! The catalogues of binaries.fadogen.app, which name every archive the app
//! installs and its digest.
//!
//! Each is published sealed: its content, its name and its date under one
//! signature, that `ssh-keygen -Y verify` checks too. The app reads nothing
//! else, so whoever could write to the server, without the key, could still
//! not make it install another archive. The name keeps one catalogue from
//! standing for another, and the date an old one from coming back.

use std::path::{Path, PathBuf};

use russh::keys::ssh_key::{PublicKey, SshSig};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::error::{InfraError, Result};
use super::{BINARIES_BASE_URL, DOWNLOAD_TIMEOUT, files, http, paths};

/// The only use the signatures of a catalogue are good for.
const SCOPE: &str = "catalogue@fadogen.app";

/// The keys whose signature the app accepts, in the format `ssh-keygen` reads.
const SIGNERS: &str = include_str!("../../catalogue-signers");

/// The document the server publishes.
#[derive(Deserialize)]
struct Sealed {
    signed: String,
    signature: String,
}

/// What the signature of a [`Sealed`] covers.
#[derive(Deserialize)]
struct Content<T> {
    name: String,
    issued: u64,
    catalogue: T,
}

/// Where the catalogues are read from, whose signature they need, and where
/// the date of the last one accepted is kept.
pub struct Catalogues {
    base_url: String,
    signers: Vec<PublicKey>,
    accepted: PathBuf,
}

/// Reads the catalogue `name`, `reverb` for example.
pub async fn fetch_catalogue<T: DeserializeOwned>(name: &str) -> Result<T> {
    Catalogues::published()?.fetch(name).await
}

/// Reads the catalogue `name` of the platform the app runs on.
pub async fn fetch_platform_catalogue<T: DeserializeOwned>(name: &str) -> Result<T> {
    fetch_catalogue(&platform_catalogue(name)).await
}

/// The name the catalogue `name` has for the platform the app runs on.
pub fn platform_catalogue(name: &str) -> String {
    format!("{name}-{}-{}", paths::platform_name(), paths::arch_name())
}

impl Catalogues {
    /// Those of binaries.fadogen.app.
    pub fn published() -> Result<Self> {
        Ok(Self {
            base_url: BINARIES_BASE_URL.to_string(),
            signers: signers(SIGNERS)?,
            accepted: paths::accepted_catalogues_dir()?,
        })
    }

    pub async fn fetch<T: DeserializeOwned>(&self, name: &str) -> Result<T> {
        let file = format!("metadata-{name}.json");
        let url = format!("{}/signed/{file}", self.base_url);
        log::debug!("[Catalogue] Reading {url}");
        let sealed: Sealed = http::fetch_json(&url, DOWNLOAD_TIMEOUT).await?;
        self.open(&file, &sealed)
    }

    /// The catalogue `sealed` holds, once proven to be `file` as it was last
    /// published.
    fn open<T: DeserializeOwned>(&self, file: &str, sealed: &Sealed) -> Result<T> {
        let refused =
            |why: String| InfraError::Download(format!("Catalogue {file} refused: {why}"));

        let signature = SshSig::from_pem(&sealed.signature)
            .map_err(|error| refused(format!("unreadable signature, {error}")))?;
        let signed = sealed.signed.as_bytes();
        if !self
            .signers
            .iter()
            .any(|signer| signer.verify(SCOPE, signed, &signature).is_ok())
        {
            return Err(refused("not signed by Fadogen".into()));
        }
        let content: Content<T> =
            serde_json::from_slice(signed).map_err(|error| refused(error.to_string()))?;
        if content.name != file {
            return Err(refused(format!("it holds {}", content.name)));
        }
        accept(&self.accepted.join(file), content.issued).map_err(|error| match error {
            Older::Than(last) => refused(format!(
                "issued at {}, before the one of {last} already read",
                content.issued
            )),
            Older::Unknown(error) => error.into(),
        })?;
        Ok(content.catalogue)
    }
}

enum Older {
    Than(u64),
    Unknown(std::io::Error),
}

/// Keeps `issued` as the date of the last catalogue read, unless it is older.
fn accept(record: &Path, issued: u64) -> std::result::Result<(), Older> {
    static RECORDS: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
    let _records = RECORDS.lock();

    let last = match std::fs::read_to_string(record) {
        // One a crash or a full disk left unreadable protects nothing, and
        // must not hold every later install back.
        Ok(text) => text.trim().parse().unwrap_or(0),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
        Err(error) => return Err(Older::Unknown(error)),
    };
    if issued < last {
        return Err(Older::Than(last));
    }
    if issued > last {
        if let Some(directory) = record.parent() {
            std::fs::create_dir_all(directory).map_err(Older::Unknown)?;
        }
        files::save_export(record, issued.to_string().as_bytes()).map_err(Older::Unknown)?;
    }
    Ok(())
}

/// The keys of a file of allowed signers: an identity, its options, the key.
fn signers(allowed: &str) -> Result<Vec<PublicKey>> {
    allowed
        .lines()
        .map(|line| {
            let key = line.splitn(3, ' ').nth(2).unwrap_or_default();
            PublicKey::from_openssh(key)
                .map_err(|error| InfraError::Download(format!("Invalid catalogue signer: {error}")))
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod tests;
