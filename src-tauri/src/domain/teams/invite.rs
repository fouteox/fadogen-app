//! Invitation ceremony for adding team members via P2P.
//!
//! Flow:
//! 1. Admin generates an invite link (CBOR + base64url)
//! 2. Invitee connects via iroh direct connection using the link data
//! 3. Both sides compute a 4-digit verification code from (age_pubkey, invite_id)
//! 4. Admin confirms the code matches → member is added

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use iroh::endpoint::Connection;
use iroh::protocol::{AcceptError, ProtocolHandler};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter};
use tokio::sync::{oneshot, RwLock};

use crate::error::{AppError, Result};

pub const INVITE_ALPN: &[u8] = b"spin/invite/1";
const MAX_STREAM_SIZE: usize = 65_536;
pub const INVITE_TIMEOUT: Duration = Duration::from_secs(120);
const LINK_PREFIX: &str = "spin://join/";

// =============================================================================
// TYPES
// =============================================================================

/// Data embedded in the invite link (serialized as CBOR → base64url).
#[derive(Serialize, Deserialize)]
pub struct InviteLinkData {
    /// Protocol version (always 1).
    pub v: u8,
    /// TopicId (32 bytes raw).
    pub t: Vec<u8>,
    /// Verifying key (32 bytes raw).
    pub k: Vec<u8>,
    /// Invite ID (16 bytes random).
    pub i: Vec<u8>,
    /// Admin EndpointId (string representation).
    pub n: String,
}

/// Sent by invitee to admin over the bidirectional stream.
#[derive(Serialize, Deserialize)]
pub struct JoinRequest {
    pub age_public_key: String,
    pub invite_id: String,
    pub display_name: String,
    #[serde(default)]
    pub relay_url: Option<String>,
}

/// Sent by admin back to invitee.
#[derive(Serialize, Deserialize)]
#[serde(tag = "status")]
pub enum JoinResponse {
    Accepted {
        team_id: String,
        blob: String,
        topic_id: String,
        #[serde(default)]
        relay_url: Option<String>,
    },
    Rejected {
        reason: String,
    },
}

/// In-memory state for a pending invitation (admin side).
pub struct PendingInvitation {
    pub invite_id: String,
    pub team_id: String,
    pub join_request: Option<JoinRequest>,
    pub response_sender: Option<oneshot::Sender<JoinResponse>>,
    pub joiner_endpoint_id: Option<String>,
    pub created_at: Instant,
}

pub type PendingInvitations = Arc<RwLock<HashMap<String, PendingInvitation>>>;

// =============================================================================
// INVITE LINK — CBOR + base64url
// =============================================================================

/// Generates an invite link from the given data.
pub fn generate_invite_link(data: &InviteLinkData) -> Result<String> {
    let mut cbor_bytes = Vec::new();
    ciborium::into_writer(data, &mut cbor_bytes)
        .map_err(|e| AppError::InvitationError(format!("CBOR encode failed: {}", e)))?;
    let encoded = URL_SAFE_NO_PAD.encode(&cbor_bytes);
    Ok(format!("{}{}", LINK_PREFIX, encoded))
}

/// Parses an invite link back into structured data.
pub fn parse_invite_link(link: &str) -> Result<InviteLinkData> {
    let payload = link
        .strip_prefix(LINK_PREFIX)
        .ok_or_else(|| AppError::InvitationError("Invalid invite link prefix".into()))?;
    let cbor_bytes = URL_SAFE_NO_PAD
        .decode(payload)
        .map_err(|e| AppError::InvitationError(format!("Base64 decode failed: {}", e)))?;
    ciborium::from_reader(&cbor_bytes[..])
        .map_err(|e| AppError::InvitationError(format!("CBOR decode failed: {}", e)))
}

// =============================================================================
// VERIFICATION CODE
// =============================================================================

/// Computes a 4-digit verification code from the invitee's public key and invite ID.
/// Both sides compute this independently — the admin verifies it matches.
pub fn compute_verification_code(age_pubkey: &str, invite_id: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(age_pubkey.as_bytes());
    hasher.update(invite_id.as_bytes());
    let hash = hasher.finalize();
    let val = u32::from_be_bytes([hash[0], hash[1], hash[2], hash[3]]) % 10000;
    format!("{:04}", val)
}

// =============================================================================
// INVITE HANDLER — iroh ProtocolHandler
// =============================================================================

/// Handles incoming invite protocol connections (admin side).
#[derive(Clone)]
pub struct InviteHandler {
    pub pending: PendingInvitations,
    app: AppHandle,
}

impl fmt::Debug for InviteHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InviteHandler")
            .field("pending_count", &"<async>")
            .finish()
    }
}

impl InviteHandler {
    pub fn new(app: AppHandle) -> Self {
        Self {
            pending: Arc::new(RwLock::new(HashMap::new())),
            app,
        }
    }
}

impl ProtocolHandler for InviteHandler {
    async fn accept(&self, connection: Connection) -> std::result::Result<(), AcceptError> {
        let result = handle_invite_connection(self, connection).await;
        if let Err(e) = &result {
            log::warn!("[Invite] Connection handler error: {}", e);
        }
        result.map_err(AcceptError::from_boxed)
    }
}

/// Internal handler for an incoming invite connection.
async fn handle_invite_connection(
    handler: &InviteHandler,
    connection: Connection,
) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let joiner_node_id = Some(connection.remote_id().to_string());
    let (mut send, mut recv) = connection.accept_bi().await?;

    // Read the length-prefixed JoinRequest
    let mut len_buf = [0u8; 4];
    recv.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > MAX_STREAM_SIZE {
        return Err(format!("Request too large: {len} bytes").into());
    }
    let mut request_bytes = vec![0u8; len];
    recv.read_exact(&mut request_bytes).await?;
    let join_request: JoinRequest = serde_json::from_slice(&request_bytes)?;

    log::info!(
        "[Invite] Received join request from '{}' for invite {}",
        join_request.display_name,
        join_request.invite_id
    );

    let invite_id = join_request.invite_id.clone();

    // Look up the pending invitation
    let response = {
        let mut pending = handler.pending.write().await;
        if let Some(invitation) = pending.get_mut(&invite_id) {
            if invitation.created_at.elapsed() > INVITE_TIMEOUT {
                pending.remove(&invite_id);
                JoinResponse::Rejected {
                    reason: "Invitation expired".into(),
                }
            } else {
                // Store the request and create a response channel
                let (tx, rx) = oneshot::channel();
                let display_name = join_request.display_name.clone();
                let age_public_key = join_request.age_public_key.clone();
                invitation.join_request = Some(join_request);
                invitation.response_sender = Some(tx);
                invitation.joiner_endpoint_id = joiner_node_id.clone();

                // Emit event for the admin UI
                let _ = handler.app.emit(crate::shared::constants::events::INVITE_JOIN_REQUEST, serde_json::json!({
                    "inviteId": &invite_id,
                    "displayName": &display_name,
                    "agePublicKey": &age_public_key,
                }));

                // Wait for admin decision (with timeout)
                drop(pending);
                match tokio::time::timeout(INVITE_TIMEOUT, rx).await {
                    Ok(Ok(response)) => response,
                    Ok(Err(_)) => JoinResponse::Rejected {
                        reason: "Invitation cancelled".into(),
                    },
                    Err(_) => JoinResponse::Rejected {
                        reason: "Timed out waiting for admin confirmation".into(),
                    },
                }
            }
        } else {
            JoinResponse::Rejected {
                reason: "Unknown invitation".into(),
            }
        }
    };

    // Send the response back
    let response_bytes = serde_json::to_vec(&response)?;
    send.write_all(&response_bytes).await?;
    send.finish()?;

    // Wait for receipt ACK (joiner finishes their send stream after receiving our response).
    // Safety timeout prevents blocking forever if the joiner crashes.
    let _ = tokio::time::timeout(Duration::from_secs(10), recv.read_to_end(0)).await;

    Ok(())
}

// =============================================================================
// TESTS
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_invite_link_roundtrip() {
        let data = InviteLinkData {
            v: 1,
            t: vec![0xAB; 32],
            k: vec![0xCD; 32],
            i: vec![0xEF; 16],
            n: "abc123nodeId".into(),
        };

        let link = generate_invite_link(&data).unwrap();
        assert!(link.starts_with(LINK_PREFIX));

        let parsed = parse_invite_link(&link).unwrap();
        assert_eq!(parsed.v, 1);
        assert_eq!(parsed.t, data.t);
        assert_eq!(parsed.k, data.k);
        assert_eq!(parsed.i, data.i);
        assert_eq!(parsed.n, data.n);
    }

    #[test]
    fn test_verification_code_deterministic() {
        let code1 = compute_verification_code("age1abc", "deadbeef");
        let code2 = compute_verification_code("age1abc", "deadbeef");
        assert_eq!(code1, code2);
        assert_eq!(code1.len(), 4);
    }

    #[test]
    fn test_verification_code_different_keys() {
        let code1 = compute_verification_code("age1abc", "deadbeef");
        let code2 = compute_verification_code("age1xyz", "deadbeef");
        // Different keys should (overwhelmingly likely) produce different codes
        assert_ne!(code1, code2);
    }

    #[test]
    fn test_parse_invalid_link() {
        assert!(parse_invite_link("https://invalid/link").is_err());
        assert!(parse_invite_link("spin://join/!!!invalid!!!").is_err());
    }
}
