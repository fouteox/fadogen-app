use super::{ErrorArgs, ErrorInfo, ProjectError, ServerError};

impl ErrorInfo for ServerError {
    fn error_info(&self) -> (&'static str, &'static str, ErrorArgs) {
        match self {
            Self::Infra(e) => e.error_info(),
            Self::Integration(e) => e.error_info(),
            Self::Team(e) => e.error_info(),
            Self::CloudProvider(d) => (
                "cloudProviderError",
                "Cloud provider error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::Validation(d) => (
                "serverValidation",
                "Server validation failed: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::InvalidInput(d) => (
                "invalidInput",
                "Invalid input: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
        }
    }
}

impl ErrorInfo for ProjectError {
    fn error_info(&self) -> (&'static str, &'static str, ErrorArgs) {
        match self {
            Self::Infra(e) => e.error_info(),
            Self::NotFound(id) => (
                "projectNotFound",
                "Project not found: {{id}}",
                ErrorArgs::Id { id: id.clone() },
            ),
            Self::AlreadyExists(path) => (
                "projectAlreadyExists",
                "Project already exists at path: {{path}}",
                ErrorArgs::Path { path: path.clone() },
            ),
            Self::HostnameCollision(name) => (
                "hostnameCollision",
                "Hostname collision: too many projects named {{name}}",
                ErrorArgs::Name { name: name.clone() },
            ),
            Self::WatcherError(d) => (
                "watcherError",
                "Directory watcher error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::NoFreePort { start, end } => (
                "noFreePort",
                "No free container port in range {{start}}-{{end}}",
                ErrorArgs::PortRange {
                    start: *start,
                    end: *end,
                },
            ),
            Self::InvalidInput(d) => (
                "invalidInput",
                "Invalid input: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::RustMissingXcodeTools => (
                "rustMissingXcodeTools",
                "Rust needs the Xcode Command Line Tools. Choose Set up Rust on the project page to install them.",
                ErrorArgs::None {},
            ),
            Self::RustMissingCc => (
                "rustMissingCc",
                "A C compiler is required. Install build-essential on Debian or Ubuntu, or gcc on Fedora.",
                ErrorArgs::None {},
            ),
            Self::RustMissingMsvc => (
                "rustMissingMsvc",
                "Install Visual Studio Build Tools with the Desktop development with C++ workload.",
                ErrorArgs::None {},
            ),
            Self::RustOutdated { minimum } => (
                "rustOutdated",
                "This project requires Rust {{minimum}} or later. Choose Set up Rust on the project page to update it.",
                ErrorArgs::Minimum {
                    minimum: minimum.clone(),
                },
            ),
            Self::RustSelectionRequired { minimum } => (
                "rustSelectionRequired",
                "Select Rust {{minimum}} or later in rust-toolchain.toml or change the active rustup override or default, then check again.",
                ErrorArgs::Minimum {
                    minimum: minimum.clone(),
                },
            ),
            Self::ServiceChangeInProgress => (
                "serviceChangeInProgress",
                "A database is being updated, reconfigured, stopped or removed; try again when it finishes",
                ErrorArgs::None {},
            ),
            Self::GenerationFailed { step, detail } => (
                "generationFailed",
                "Project generation failed at step '{{step}}': {{detail}}",
                ErrorArgs::StepDetail {
                    step: step.clone(),
                    detail: detail.clone(),
                },
            ),
            Self::CommandFailed {
                command,
                exit_code,
                stderr,
            } => (
                "commandFailed",
                "Command '{{command}}' failed: {{detail}}",
                ErrorArgs::CommandDetail {
                    command: command.clone(),
                    detail: format!("exit {exit_code}: {stderr}"),
                },
            ),
        }
    }
}
