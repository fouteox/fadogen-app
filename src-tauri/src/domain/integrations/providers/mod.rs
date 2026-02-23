//! Provider-specific credential validation.

pub mod bearer;
pub mod bunny;
pub mod cloudflare;
pub mod scaleway;

pub(crate) use crate::infra::http::{api_client, send_validated};
