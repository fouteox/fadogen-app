use super::{ErrorArgs, ErrorInfo, InfraError};

impl ErrorInfo for InfraError {
    fn error_info(&self) -> (&'static str, &'static str, ErrorArgs) {
        match self {
            Self::Database(e) => (
                "database",
                "Database error: {{detail}}",
                ErrorArgs::Detail {
                    detail: e.to_string(),
                },
            ),
            Self::Migration(e) => (
                "migration",
                "Database migration failed: {{detail}}",
                ErrorArgs::Detail {
                    detail: e.to_string(),
                },
            ),
            Self::Io(e) => (
                "io",
                "I/O error: {{detail}}",
                ErrorArgs::Detail {
                    detail: e.to_string(),
                },
            ),
            Self::Path(d) => (
                "path",
                "Path error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::Download(d) => (
                "download",
                "Download error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::NotFound(url) => (
                "downloadNotFound",
                "Nothing published at {{path}}",
                ErrorArgs::Path { path: url.clone() },
            ),
            Self::InUse(path) => (
                "inUse",
                "A program outside Fadogen holds {{path}}: close it, then try again",
                ErrorArgs::Path { path: path.clone() },
            ),
            Self::Keyring(d) => (
                "keyring",
                "Keyring error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::Ssh(d) => (
                "ssh",
                "SSH error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
        }
    }
}
