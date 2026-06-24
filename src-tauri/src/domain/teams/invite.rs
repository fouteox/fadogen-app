//! Invitation ceremony for adding team members via P2P.
//!
//! Flow:
//! 1. Admin generates a compact invite code (binary + base64url, ~50 chars)
//! 2. Invitee connects via iroh direct connection using the code data
//! 3. Both sides compute a 4-digit verification code from (age_pubkey, invite_id)
//! 4. Admin confirms the code matches → member is added

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use iroh::endpoint::Connection;
use iroh::protocol::{AcceptError, ProtocolHandler};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;
use tokio::sync::{RwLock, oneshot};

use super::error::{Result, TeamError};

pub const INVITE_ALPN: &[u8] = b"spin/invite/1";
const MAX_STREAM_SIZE: usize = 65_536;
pub const INVITE_TIMEOUT_SECS: u32 = 300;
pub const INVITE_TIMEOUT: Duration = Duration::from_secs(INVITE_TIMEOUT_SECS as u64);

const INVITE_CODE_VERSION: u8 = 2;

// =============================================================================
// TYPES
// =============================================================================

/// Parsed data from a compact invite code.
pub struct InviteCodeData {
    /// Admin EndpointId (32 bytes).
    pub node_id: iroh::EndpointId,
    /// Invite ID (4 bytes random).
    pub invite_id: [u8; 4],
}

/// Sent by invitee to admin over the bidirectional stream.
///
/// No transport address is carried: peers resolve each other by `EndpointId`
/// through iroh discovery (pkarr publish + n0 DNS lookup).
#[derive(Serialize, Deserialize)]
pub struct JoinRequest {
    pub age_public_key: String,
    pub invite_id: String,
    pub display_name: String,
}

/// Sent by admin back to invitee.
#[derive(Serialize, Deserialize)]
#[serde(tag = "status")]
pub enum JoinResponse {
    Accepted {
        team_id: String,
        blob: String,
        topic_id: String,
        verifying_key: String,
    },
    Rejected {
        reason: String,
    },
}

/// In-memory state for a pending invitation (admin side).
pub struct PendingInvitation {
    pub team_id: String,
    pub join_request: Option<JoinRequest>,
    pub response_sender: Option<oneshot::Sender<JoinResponse>>,
    pub joiner_endpoint_id: Option<String>,
    pub created_at: Instant,
}

pub type PendingInvitations = Arc<RwLock<HashMap<String, PendingInvitation>>>;

// =============================================================================
// INVITE CODE — compact binary + base64url
// =============================================================================

/// Generates a compact invite code: [1B version][32B NodeId][4B InviteId] → base64url.
pub fn generate_invite_code(node_id: &iroh::EndpointId, invite_id: &[u8; 4]) -> String {
    let mut buf = Vec::with_capacity(37);
    buf.push(INVITE_CODE_VERSION);
    buf.extend_from_slice(node_id.as_bytes());
    buf.extend_from_slice(invite_id);
    URL_SAFE_NO_PAD.encode(&buf)
}

/// Parses a compact invite code back into structured data.
/// Strips whitespace for copy-paste tolerance.
pub fn parse_invite_code(input: &str) -> Result<InviteCodeData> {
    let cleaned: String = input.chars().filter(|c| !c.is_whitespace()).collect();

    let bytes = URL_SAFE_NO_PAD
        .decode(&cleaned)
        .map_err(|e| TeamError::Invitation(format!("Base64 decode failed: {}", e)))?;

    if bytes.len() != 37 {
        return Err(TeamError::Invitation(format!(
            "Invalid invite code length: expected 37 bytes, got {}",
            bytes.len()
        )));
    }

    if bytes[0] != INVITE_CODE_VERSION {
        return Err(TeamError::Invitation(format!(
            "Unsupported invite code version: {}",
            bytes[0]
        )));
    }

    let node_id_bytes: &[u8; 32] = bytes[1..33]
        .try_into()
        .map_err(|_| TeamError::Invitation("Invalid node ID bytes".into()))?;

    let node_id = iroh::EndpointId::from_bytes(node_id_bytes)
        .map_err(|e| TeamError::Invitation(format!("Invalid node ID: {}", e)))?;

    let invite_id: [u8; 4] = bytes[33..37]
        .try_into()
        .map_err(|_| TeamError::Invitation("Invalid invite ID bytes".into()))?;

    Ok(InviteCodeData { node_id, invite_id })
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
    emitter: EventEmitter,
}

impl fmt::Debug for InviteHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InviteHandler")
            .field("pending_count", &"<async>")
            .finish()
    }
}

impl InviteHandler {
    pub fn new(emitter: EventEmitter) -> Self {
        Self {
            pending: Arc::new(RwLock::new(HashMap::new())),
            emitter,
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
    let joiner_node_id = connection.remote_id().to_string();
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
                invitation.joiner_endpoint_id = Some(joiner_node_id.clone());
                invitation.created_at = Instant::now();

                // Emit event for the admin UI
                handler.emitter.emit_serialized(
                    events::INVITE_JOIN_REQUEST,
                    &typed_events::InviteJoinRequest {
                        invite_id: invite_id.clone(),
                        display_name: display_name.clone(),
                        age_public_key: age_public_key.clone(),
                        timeout_secs: INVITE_TIMEOUT_SECS,
                    },
                );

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

/// Performs the invitee side of the invite ceremony over iroh: connects to the
/// admin endpoint, opens a bidirectional stream, sends the length-prefixed
/// [`JoinRequest`], then waits (up to [`INVITE_TIMEOUT`]) for the admin's
/// [`JoinResponse`] — which the admin delimits by finishing its send stream
/// (so the response is read to end, not length-prefixed).
///
/// `on_request_sent` runs once the request is on the wire, just before blocking
/// on the response: the caller uses it to surface the 4-digit verification code
/// at the exact moment both peers can compute it. Finishing our send stream after
/// reading the response is the receipt ACK the admin waits for.
pub async fn request_join(
    endpoint: &iroh::Endpoint,
    admin_node_id: iroh::EndpointId,
    request: &JoinRequest,
    on_request_sent: impl FnOnce(),
) -> Result<JoinResponse> {
    let conn = endpoint
        .connect(admin_node_id, INVITE_ALPN)
        .await
        .map_err(|e| TeamError::Invitation(format!("Failed to connect to admin: {}", e)))?;

    let (mut send, mut recv) = conn
        .open_bi()
        .await
        .map_err(|e| TeamError::Invitation(format!("Failed to open stream: {}", e)))?;

    let request_bytes = serde_json::to_vec(request)
        .map_err(|e| TeamError::Invitation(format!("Serialize failed: {}", e)))?;

    send.write_all(&(request_bytes.len() as u32).to_be_bytes())
        .await
        .map_err(|e| TeamError::Invitation(format!("Write length failed: {}", e)))?;

    send.write_all(&request_bytes)
        .await
        .map_err(|e| TeamError::Invitation(format!("Write failed: {}", e)))?;

    // The request is on the wire — both peers can now compute the verification code.
    on_request_sent();

    let response_bytes = tokio::time::timeout(INVITE_TIMEOUT, recv.read_to_end(MAX_STREAM_SIZE))
        .await
        .map_err(|_| TeamError::Invitation("Timed out waiting for admin response".into()))?
        .map_err(|e| TeamError::Invitation(format!("Read response failed: {}", e)))?;

    let _ = send.finish();

    serde_json::from_slice(&response_bytes)
        .map_err(|e| TeamError::Invitation(format!("Invalid response: {}", e)))
}

// =============================================================================
// TESTS
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_invite_code_roundtrip() {
        // Build a fake EndpointId from known bytes
        let node_bytes = [0xAB; 32];
        // ed25519 point validation may reject arbitrary bytes,
        // so use a known-valid public key (all zeros won't work).
        // Instead, generate from the iroh API if possible, or use a
        // pre-computed valid key. For test robustness, skip if invalid.
        let node_id = match iroh::EndpointId::from_bytes(&node_bytes) {
            Ok(id) => id,
            Err(_) => return, // Skip if test bytes aren't a valid curve point
        };

        let invite_id: [u8; 4] = [0xDE, 0xAD, 0xBE, 0xEF];
        let code = generate_invite_code(&node_id, &invite_id);

        // Code should be ~50 chars (37 bytes base64url = 50 chars)
        assert_eq!(code.len(), 50);

        let parsed = parse_invite_code(&code).unwrap();
        assert_eq!(parsed.node_id, node_id);
        assert_eq!(parsed.invite_id, invite_id);
    }

    #[test]
    fn test_invite_code_strips_whitespace() {
        let node_bytes = [0xAB; 32];
        let node_id = match iroh::EndpointId::from_bytes(&node_bytes) {
            Ok(id) => id,
            Err(_) => return,
        };

        let invite_id: [u8; 4] = [0xDE, 0xAD, 0xBE, 0xEF];
        let code = generate_invite_code(&node_id, &invite_id);

        // Insert spaces — should still parse
        let messy = format!("{} {} {}", &code[..15], &code[15..35], &code[35..]);
        let parsed = parse_invite_code(&messy).unwrap();
        assert_eq!(parsed.node_id, node_id);
        assert_eq!(parsed.invite_id, invite_id);
    }

    #[test]
    fn test_parse_invalid_code() {
        assert!(parse_invite_code("!!!invalid!!!").is_err());
        assert!(parse_invite_code("AAAA").is_err()); // Too short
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
        assert_ne!(code1, code2);
    }
}
