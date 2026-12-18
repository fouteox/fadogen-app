//! Discover the global toolchain without invoking a compiler or a shim.
//! Even a version query can select a project override or trigger an install.

use super::{Result, cargo_home, find_tool, go};
use crate::infra::paths;
use std::env::{self, consts::EXE_SUFFIX};
use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum CompilerLanguage {
    Rust,
    Go,
}

#[derive(Debug, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum CompilerSource {
    System,
    Rustup,
    Mise,
    Fadogen,
}

#[derive(Debug, PartialEq, Eq, serde::Serialize, specta::Type)]
pub struct CompilerInfo {
    pub source: CompilerSource,
    pub path: String,
    pub version: Option<String>,
}

pub async fn detect(language: CompilerLanguage) -> Result<Option<CompilerInfo>> {
    tokio::task::spawn_blocking(move || {
        let path = env::var_os("PATH").unwrap_or_default();
        Ok(match language {
            CompilerLanguage::Go => detect_go(&path, &paths::bin_dir()?, &paths::shims_dir()?),
            CompilerLanguage::Rust => {
                let rustup = env::var_os("RUSTUP_HOME")
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .or_else(|| dirs::home_dir().map(|p| p.join(".rustup")));
                detect_rust(&path, &cargo_home()?, rustup.as_deref())
            }
        })
    })
    .await
    .map_err(std::io::Error::other)?
}

fn detect_go(path: &OsStr, storage: &Path, shims: &Path) -> Option<CompilerInfo> {
    let binary = go::system_go(path, shims).unwrap_or_else(|| go::managed_go(storage));
    if !binary.is_file() {
        return None;
    }
    let (source, version) = if is_mise_shim(&binary) {
        (CompilerSource::Mise, mise_go_version(&binary))
    } else if binary.starts_with(storage.join("go")) {
        (CompilerSource::Fadogen, go_version(&binary))
    } else {
        (CompilerSource::System, go_version(&binary))
    };
    Some(CompilerInfo {
        source,
        path: binary.display().to_string(),
        version,
    })
}

fn is_mise_shim(binary: &Path) -> bool {
    binary
        .canonicalize()
        .is_ok_and(|p| p.file_stem() == Some(OsStr::new("mise")))
}

// A local "latest" link says what is installed, not what the shim selects.
// Only follow an explicit global selection and its corresponding SDK.
fn mise_go_version(shim: &Path) -> Option<String> {
    let selection = env::var("MISE_GO_VERSION").ok().or_else(|| {
        let config = env::var_os("MISE_GLOBAL_CONFIG_FILE")
            .map(PathBuf::from)
            .or_else(|| {
                env::var_os("MISE_CONFIG_DIR").map(|dir| PathBuf::from(dir).join("config.toml"))
            })
            .or_else(|| dirs::home_dir().map(|home| home.join(".config/mise/config.toml")))?;
        if !config.is_absolute() {
            return None;
        }
        let table = read_text(&config)?.parse::<toml::Table>().ok()?;
        Some(table.get("tools")?.get("go")?.as_str()?.to_owned())
    })?;
    mise_go_sdk(shim, &selection)
}

fn mise_go_sdk(shim: &Path, selection: &str) -> Option<String> {
    if selection != "latest" && !selection.split('.').all(|part| part.parse::<u32>().is_ok()) {
        return None;
    }
    let sdk = shim.parent()?.parent()?.join("installs/go").join(selection);
    let compiler = sdk.join(format!("bin/go{EXE_SUFFIX}"));
    let version = go_version(&compiler)?;
    (selection == "latest"
        || version == selection
        || version
            .strip_prefix(selection)
            .is_some_and(|tail| tail.starts_with('.')))
    .then_some(version)
}

fn go_version(binary: &Path) -> Option<String> {
    let resolved = binary.canonicalize().ok()?;
    if resolved.file_stem()? != "go" {
        return None;
    }
    let sdk = resolved.parent()?.parent()?;
    let text = read_text(&sdk.join("VERSION"))?;
    let version = text.lines().next()?.strip_prefix("go")?;
    let release = version.strip_prefix("1.")?;
    for separator in [".", "rc", "beta"] {
        if let Some((minor, patch)) = release.split_once(separator) {
            minor.parse::<u32>().ok()?;
            patch.parse::<u32>().ok()?;
            return Some(version.to_owned());
        }
    }
    release.parse::<u32>().ok()?;
    Some(version.to_owned())
}

fn detect_rust(path: &OsStr, cargo: &Path, rustup: Option<&Path>) -> Option<CompilerInfo> {
    let (binary, source) = if let Some(manager) = find_tool("rustup", cargo, path) {
        let compiler = rustup.and_then(default_rustc);
        (compiler.unwrap_or(manager), CompilerSource::Rustup)
    } else {
        let compiler = find_tool("rustc", cargo, path)?;
        let source = if is_mise_shim(&compiler) {
            CompilerSource::Mise
        } else {
            CompilerSource::System
        };
        (compiler, source)
    };
    Some(CompilerInfo {
        source,
        path: binary.display().to_string(),
        version: rust_version(&binary),
    })
}

fn read_text(path: &Path) -> Option<String> {
    if !path.is_file() || path.metadata().ok()?.len() > 2 * 1024 * 1024 {
        return None;
    }
    fs::read_to_string(path).ok()
}

fn default_rustc(home: &Path) -> Option<PathBuf> {
    let settings = read_text(&home.join("settings.toml"))?
        .parse::<toml::Table>()
        .ok()?;
    let name = settings.get("default_toolchain")?.as_str()?;
    if Path::new(name).file_name()? != name {
        return None;
    }
    let compiler = home
        .join("toolchains")
        .join(name)
        .join("bin")
        .join(format!("rustc{EXE_SUFFIX}"));
    compiler.is_file().then_some(compiler)
}

fn rust_version(binary: &Path) -> Option<String> {
    let resolved = binary.canonicalize().ok()?;
    if resolved.file_stem()? != "rustc" {
        return None;
    }
    let rustlib = resolved.parent()?.parent()?.join("lib/rustlib");
    if let Some(manifest) = read_text(&rustlib.join("multirust-channel-manifest.toml")) {
        let table = manifest.parse::<toml::Table>().ok()?;
        let version = table.get("pkg")?.get("rustc")?.get("version")?.as_str()?;
        return rust_release(version);
    }
    // System packages can ship just the compiler and the standard library.
    // The metadata header names the rustc that built the host library.
    let libs = rustlib.join(env!("FADOGEN_TARGET")).join("lib");
    let mut candidates = fs::read_dir(libs)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|p| {
            p.extension() == Some(OsStr::new("rmeta"))
                && p.file_stem()
                    .is_some_and(|s| s.to_string_lossy().starts_with("libstd-"))
                && p.is_file()
        });
    let metadata = candidates.next()?;
    if candidates.next().is_some() {
        return None;
    }
    let mut header = Vec::new();
    fs::File::open(metadata)
        .ok()?
        .take(256)
        .read_to_end(&mut header)
        .ok()?;
    let text = String::from_utf8_lossy(&header);
    rust_release(text.strip_prefix("rust")?.split_once("rustc ")?.1)
}

fn rust_release(text: &str) -> Option<String> {
    let version = text.split_whitespace().next()?;
    semver::Version::parse(version).ok().map(|v| v.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_tool(dir: &Path, name: &str) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let binary = dir.join(format!("{name}{EXE_SUFFIX}"));
        crate::shared::test_exec::write_executable(
            &binary,
            "#!/bin/sh\ntouch \"$0.was-run\"\n",
            0o755,
        );
        binary
    }

    #[test]
    fn absence_creates_no_directory_and_skips_relative_paths_and_fadogen_launchers() {
        let temp = tempfile::tempdir().unwrap();
        let storage = temp.path().join("storage");
        let shims = temp.path().join("shims");
        fake_tool(&shims, "go");
        let path = env::join_paths([Path::new("vendor/bin"), &shims]).unwrap();
        assert_eq!(detect_go(&path, &storage, &shims), None);
        assert_eq!(detect_rust(&path, &storage, None), None);
        assert!(!storage.exists());
    }

    #[test]
    fn go_reports_the_sdk_on_path_before_the_managed_one_and_keeps_unknown_shims() {
        let temp = tempfile::tempdir().unwrap();
        let storage = temp.path().join("storage");
        let shims = temp.path().join("shims");
        let managed = fake_tool(&storage.join("go").join("bin"), "go");
        fs::write(storage.join("go/VERSION"), "go1.27.5\ntime 2026-12-04").unwrap();
        let local = detect_go(OsStr::new(""), &storage, &shims).unwrap();
        assert_eq!(local.source, CompilerSource::Fadogen);
        assert_eq!(local.version.as_deref(), Some("1.27.5"));
        assert_eq!(local.path, managed.display().to_string());
        let bin = temp.path().join("bin");
        let system = fake_tool(&bin, "go");
        let detect = || detect_go(bin.as_os_str(), &storage, &shims).unwrap();
        assert_eq!(detect().version, None);
        fs::write(temp.path().join("VERSION"), "go1.28rc1").unwrap();
        let info = detect();
        assert_eq!(info.source, CompilerSource::System);
        // Windows preserves the case of the extension in PATHEXT.
        assert!(info.path.eq_ignore_ascii_case(&system.to_string_lossy()));
        assert_eq!(info.version.as_deref(), Some("1.28rc1"));
        assert!(!system.with_extension("was-run").exists());
    }

    #[test]
    fn mise_needs_an_explicit_selection_and_a_matching_local_compiler() {
        let temp = tempfile::tempdir().unwrap();
        let shim = temp.path().join("shims/go");
        let sdk = temp.path().join("installs/go/1.26");
        fake_tool(&sdk.join("bin"), "go");
        fs::write(sdk.join("VERSION"), "go1.26.3").unwrap();
        assert_eq!(mise_go_sdk(&shim, "1.26").as_deref(), Some("1.26.3"));
        fs::write(sdk.join("VERSION"), "go1.27.4").unwrap();
        assert_eq!(mise_go_sdk(&shim, "1.26"), None);
        assert_eq!(mise_go_sdk(&shim, "1.27"), None);
        assert_eq!(mise_go_sdk(&shim, "../go/1.26"), None);
    }

    #[test]
    fn rustup_uses_the_installed_default_and_ignores_directory_overrides() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let manager = fake_tool(&home.join("bin"), "rustup");
        let bin = home.join("system/bin");
        fake_tool(&bin, "rustc");
        let detect = || detect_rust(bin.as_os_str(), home, Some(home)).unwrap();
        assert!(
            detect()
                .path
                .eq_ignore_ascii_case(&manager.to_string_lossy())
        );
        assert_eq!(detect().version, None);
        let sdk = home.join("toolchains").join("stable-host");
        let compiler = fake_tool(&sdk.join("bin"), "rustc");
        let manifest = sdk.join("lib/rustlib/multirust-channel-manifest.toml");
        fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        fs::write(manifest, "[pkg.rustc]\nversion = '1.100.1 (abc)'").unwrap();
        let settings = home.join("settings.toml");
        fs::write(&settings, "default_toolchain='../toolchains/stable-host'").unwrap();
        assert_eq!(detect().version, None);
        fs::write(
            &settings,
            "default_toolchain='stable-host'\n[overrides]\n'/work'='nightly-host'",
        )
        .unwrap();
        let info = detect();
        assert_eq!(info.source, CompilerSource::Rustup);
        assert_eq!(info.path, compiler.display().to_string());
        assert_eq!(info.version.as_deref(), Some("1.100.1"));
        assert!(!manager.with_extension("was-run").exists());
        assert!(!compiler.with_extension("was-run").exists());
    }

    #[test]
    fn system_rust_reads_only_unambiguous_host_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        fake_tool(&home.join("bin"), "rustc");
        let detect = || detect_rust(OsStr::new(""), home, None).unwrap();
        let libs = home
            .join("lib/rustlib")
            .join(env!("FADOGEN_TARGET"))
            .join("lib");
        fs::create_dir_all(&libs).unwrap();
        let metadata = libs.join("libstd-abc.rmeta");
        fs::write(&metadata, "unexpected contents").unwrap();
        assert_eq!(detect().version, None);
        fs::write(&metadata, b"rust\0\xFF\x12rustc 1.101.0-nightly (abc)").unwrap();
        assert_eq!(detect().source, CompilerSource::System);
        assert_eq!(detect().version.as_deref(), Some("1.101.0-nightly"));
        fs::write(libs.join("libstd-xyz.rmeta"), "rust\0rustc 1.100.1 (abc)").unwrap();
        assert_eq!(detect().version, None);
    }
}
