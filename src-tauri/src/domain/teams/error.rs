use thiserror::Error;

#[derive(Debug, Error)]
pub enum TeamError {
    #[error(transparent)]
    Infra(#[from] crate::infra::error::InfraError),

    #[error("Team not found: {0}")]
    NotFound(String),
    #[error("Member already exists: {0}")]
    MemberAlreadyExists(String),
    #[error("Member not found: {0}")]
    MemberNotFound(String),
    #[error("Admin rights required for: {0}")]
    NotAdmin(String),
    #[error("Cannot remove self: {0}")]
    CannotRemoveSelf(String),
    #[error("Last admin: {0}")]
    LastAdmin(String),
    #[error("Not senior to admin: {0}")]
    NotSeniorAdmin(String),
    #[error("No team selected")]
    NoTeamSelected,
    #[error("Invitation error: {0}")]
    Invitation(String),
    #[error("Sync error: {0}")]
    Sync(String),
    #[error("Crypto error: {0}")]
    Crypto(String),
    #[error("CRDT error: {0}")]
    Crdt(String),
    #[error("Signature invalid: {0}")]
    SignatureInvalid(String),
    #[error("Invalid input: {0}")]
    InvalidInput(String),
    #[error("Identity error: {0}")]
    Identity(String),
}

impl From<sqlx::Error> for TeamError {
    fn from(e: sqlx::Error) -> Self {
        Self::Infra(e.into())
    }
}

impl From<keyring_core::Error> for TeamError {
    fn from(e: keyring_core::Error) -> Self {
        Self::Infra(e.into())
    }
}

pub type Result<T> = std::result::Result<T, TeamError>;
