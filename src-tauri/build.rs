use std::collections::BTreeMap;
use std::fs;

/// Path of the pin manifest shared with `scripts/setup-binaries.ts`,
/// relative to the crate root.
const BUNDLED_VERSIONS: &str = "../bundled-versions.json";

/// Exposes every pin of `bundled-versions.json` as a `BUNDLED_<NAME>_VERSION`
/// compile-time environment variable, read by the crate with `env!`. The
/// manifest is the single source of truth for bundled binary versions, so a
/// pin bump reaches the native binary and the container image together.
fn export_bundled_versions() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed={BUNDLED_VERSIONS}");
    let raw = fs::read_to_string(BUNDLED_VERSIONS)?;
    let versions: BTreeMap<String, String> = serde_json::from_str(&raw)?;
    for (name, version) in versions {
        let name = name.to_ascii_uppercase();
        println!("cargo:rustc-env=BUNDLED_{name}_VERSION={version}");
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!(
        "cargo:rustc-env=FADOGEN_TARGET={}",
        std::env::var("TARGET")?
    );
    println!("cargo:rerun-if-changed=migrations");
    // The Ansible bundle is embedded via `include_dir!`, which doesn't track its
    // files on stable; rebuild when any playbook/role changes.
    println!("cargo:rerun-if-changed=ansible");
    export_bundled_versions().map_err(|error| format!("{BUNDLED_VERSIONS}: {error}"))?;
    tauri_build::build();
    Ok(())
}
