use serde::Serialize;
use thiserror::Error;

use crate::domain::dns01::binding::Dns01Error;
use crate::domain::identity::error::IdentityError;
use crate::domain::integrations::error::IntegrationError;
use crate::domain::projects::error::ProjectError;
use crate::domain::servers::error::ServerError;
use crate::domain::services::error::ServiceError;
use crate::domain::teams::error::TeamError;
use crate::infra::error::InfraError;

mod args;
mod dns01;
mod infrastructure;
mod projects;
mod services;
mod teams;

use args::ErrorArgs;

#[derive(Debug, Error)]
pub enum AppError {
    #[error(transparent)]
    Infra(#[from] InfraError),
    #[error(transparent)]
    Service(#[from] ServiceError),
    #[error(transparent)]
    Team(#[from] TeamError),
    #[error(transparent)]
    Identity(#[from] IdentityError),
    #[error(transparent)]
    Integration(#[from] IntegrationError),
    #[error(transparent)]
    Project(#[from] ProjectError),
    #[error(transparent)]
    Server(#[from] ServerError),
    #[error(transparent)]
    Dns01(#[from] Dns01Error),
}

impl From<crate::domain::servers::deployment::shared::SiteLinkError> for AppError {
    fn from(e: crate::domain::servers::deployment::shared::SiteLinkError) -> Self {
        use crate::domain::servers::deployment::shared::SiteLinkError;
        match e {
            SiteLinkError::Team(e) => e.into(),
            SiteLinkError::Dns01(e) => e.into(),
        }
    }
}

// Shorthand conversions so `?` works from sqlx::Error / std::io::Error
// directly to AppError without intermediate domain errors.
impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> Self {
        Self::Infra(e.into())
    }
}

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        Self::Infra(e.into())
    }
}

impl From<sqlx::migrate::MigrateError> for AppError {
    fn from(e: sqlx::migrate::MigrateError) -> Self {
        Self::Infra(e.into())
    }
}

/// Returns `(kind, message_template, args)` for frontend serialization.
///
/// Implemented on each domain error to keep serialization knowledge close to
/// the error definitions while avoiding Serde as a domain dependency.
trait ErrorInfo {
    fn error_info(&self) -> (&'static str, &'static str, ErrorArgs);
}

impl Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let (kind, message, args) = match self {
            Self::Infra(e) => e.error_info(),
            Self::Service(e) => e.error_info(),
            Self::Team(e) => e.error_info(),
            Self::Identity(e) => e.error_info(),
            Self::Integration(e) => e.error_info(),
            Self::Project(e) => e.error_info(),
            Self::Server(e) => e.error_info(),
            Self::Dns01(e) => e.error_info(),
        };

        wire::AppError {
            kind,
            message,
            args,
        }
        .serialize(serializer)
    }
}

/// The IPC payload is the single source for serialization and TypeScript export.
mod wire {
    #[derive(serde::Serialize, specta::Type)]
    pub struct AppError {
        pub kind: &'static str,
        pub message: &'static str,
        pub args: super::ErrorArgs,
    }
}

impl specta::Type for AppError {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        wire::AppError::definition(types)
    }
}

pub type Result<T> = std::result::Result<T, AppError>;

#[cfg(test)]
mod tests;
