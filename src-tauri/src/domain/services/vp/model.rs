//! Vite+ domain models, mirroring the JSON printed by `vp env`.

use serde::{Deserialize, Serialize};

pub const DISPLAY_NAME: &str = "Vite+";

/// A component whose versions vp manages: the Node.js runtime or one of the
/// package-manager families.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum VpComponent {
    Node,
    Npm,
    Pnpm,
    Yarn,
    Bun,
}

impl VpComponent {
    /// The family name vp uses as a scope (`vp env list pnpm`,
    /// `vp env default --unset node`).
    pub fn scope(self) -> &'static str {
        match self {
            Self::Node => "node",
            Self::Npm => "npm",
            Self::Pnpm => "pnpm",
            Self::Yarn => "yarn",
            Self::Bun => "bun",
        }
    }

    /// The selector vp expects for one version of this component: bare
    /// versions select Node.js, package managers use `name@version`.
    pub fn spec(self, version: &str) -> String {
        match self {
            Self::Node => version.to_string(),
            pm => format!("{}@{}", pm.scope(), version),
        }
    }
}

/// A locally installed version, as listed by `vp env list --json`.
///
/// vp also reports a `current` flag, which depends on the directory the
/// command runs in; the app has no project context on this page, so it is
/// not surfaced.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct VpInstalledVersion {
    pub version: String,
    /// Explicit global default set through `vp env default`.
    pub default: bool,
}

/// A version available from the registries, as listed by
/// `vp env list-remote --json`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct VpRemoteVersion {
    pub version: String,
    /// LTS codename; vp only prints it for Node.js.
    pub lts: Option<String>,
    /// Newest version of the component.
    pub latest: bool,
}

/// Versions grouped by package-manager family, the four families vp manages.
///
/// No serde defaults on purpose: they would make every field optional in the
/// generated TypeScript, and vp prints every family on unscoped calls.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct VpPackageManagers<T> {
    pub npm: Vec<T>,
    pub pnpm: Vec<T>,
    pub yarn: Vec<T>,
    pub bun: Vec<T>,
}

impl<T> Default for VpPackageManagers<T> {
    fn default() -> Self {
        Self {
            npm: Vec::new(),
            pnpm: Vec::new(),
            yarn: Vec::new(),
            bun: Vec::new(),
        }
    }
}

/// Output of `vp env list --json`: everything installed locally.
#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
pub struct VpEnvList {
    pub node: Vec<VpInstalledVersion>,
    pub package_managers: VpPackageManagers<VpInstalledVersion>,
}

/// Output of `vp env list-remote --json`: everything installable.
#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
pub struct VpEnvListRemote {
    pub node: Vec<VpRemoteVersion>,
    pub package_managers: VpPackageManagers<VpRemoteVersion>,
}

/// Status of the vp installation (local-only, no network).
#[derive(Debug, Clone, Serialize, specta::Type)]
pub enum VpStatus {
    /// vp is installed.
    Ready { version: String },
    /// vp is not installed.
    Missing,
}

/// Result of a vp update check (network-bound, resolved off the render path).
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct VpUpdate {
    pub latest_version: Option<String>,
    pub update_available: bool,
}
