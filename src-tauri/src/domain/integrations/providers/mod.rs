//! Provider-specific credential validation.

pub mod bearer;
pub mod bunny;
pub mod cloudflare;
pub mod scaleway;

pub(crate) use crate::infrastructure::http::{api_client as http_client, send_validated};
