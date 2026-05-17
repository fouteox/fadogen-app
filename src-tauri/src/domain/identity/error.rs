use thiserror::Error;

#[derive(Debug, Error)]
pub enum IdentityError {
    #[error(transparent)]
    Infra(#[from] crate::infra::error::InfraError),

    #[error("Identity error: {0}")]
    Identity(String),
    #[error("Blob error: {0}")]
    Blob(String),
}

impl From<sqlx::Error> for IdentityError {
    fn from(e: sqlx::Error) -> Self {
        Self::Infra(e.into())
    }
}

impl From<std::io::Error> for IdentityError {
    fn from(e: std::io::Error) -> Self {
        Self::Infra(e.into())
    }
}

impl From<keyring_core::Error> for IdentityError {
    fn from(e: keyring_core::Error) -> Self {
        Self::Infra(e.into())
    }
}

pub type Result<T> = std::result::Result<T, IdentityError>;
