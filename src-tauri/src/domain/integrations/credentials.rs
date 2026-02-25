//! Integration credentials stored in the encrypted team blob.

use super::error::{IntegrationError, Result};
use serde::{Deserialize, Serialize};

/// Typed credentials for each authentication method.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IntegrationCredentials {
    BearerToken {
        token: String,
    },
    ApiKey {
        api_key: String,
    },
    CloudflareAuth {
        email: String,
        global_api_key: String,
        r2_access_key_id: Option<String>,
        r2_secret_access_key: Option<String>,
    },
    AccessKeyAndSecret {
        access_key: String,
        secret_key: String,
        region: String,
    },
}

macro_rules! credential_accessor {
    (@ret $single:ident) => { $single };
    (@ret $first:ident, $($rest:ident),+) => { ($first, $($rest),+) };
    ($fn_name:ident, $variant:ident { $($field:ident),+ }, $ret:ty, $label:literal) => {
        pub fn $fn_name(&self) -> Result<$ret> {
            match self {
                Self::$variant { $($field),+, .. } => Ok(credential_accessor!(@ret $($field),+)),
                _ => Err(IntegrationError::Validation(
                    concat!("Expected ", $label, " credentials").into(),
                )),
            }
        }
    };
}

impl IntegrationCredentials {
    /// Serializes credentials to a JSON string for blob storage.
    pub fn to_json(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|e| {
            IntegrationError::Validation(format!("Failed to serialize credentials: {e}"))
        })
    }

    credential_accessor!(as_bearer_token, BearerToken { token }, &str, "bearer token");
    credential_accessor!(as_api_key, ApiKey { api_key }, &str, "API key");
    credential_accessor!(
        as_access_key_and_secret,
        AccessKeyAndSecret {
            access_key,
            secret_key,
            region
        },
        (&str, &str, &str),
        "access key and secret"
    );

    pub fn as_cloudflare_auth(&self) -> Result<(&str, &str, Option<&str>, Option<&str>)> {
        match self {
            Self::CloudflareAuth {
                email,
                global_api_key,
                r2_access_key_id,
                r2_secret_access_key,
            } => Ok((
                email,
                global_api_key,
                r2_access_key_id.as_deref(),
                r2_secret_access_key.as_deref(),
            )),
            _ => Err(IntegrationError::Validation(
                "Expected Cloudflare auth credentials".into(),
            )),
        }
    }
}
