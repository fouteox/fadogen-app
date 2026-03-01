use crate::infra::error::InfraError;

/// Fills a buffer with cryptographically secure random bytes.
pub fn fill_random(buf: &mut [u8]) -> Result<(), InfraError> {
    getrandom::fill(buf)
        .map_err(|e| InfraError::Io(std::io::Error::other(e)))
}
