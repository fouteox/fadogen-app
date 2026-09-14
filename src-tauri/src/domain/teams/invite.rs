//! Invitation ceremony for adding team members via P2P.
//!
//! Flow:
//! 1. Admin generates a compact invite code (binary + base64url, ~50 chars)
//! 2. Invitee connects via iroh direct connection using the code data
//! 3. Both sides compute a 6-digit SAS over the QUIC channel binding, both public
//!    keys, and the invite id (channel-bound, so a MITM's two channels never match)
//! 4. Admin confirms the SAS matches → member is added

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

pub const INVITE_ALPN: &[u8] = b"fadogen/invite/1";
const MAX_STREAM_SIZE: usize = 65_536;
/// The admin's response carries the team blob its invitation has just added a member to,
/// which the growth budget bounds. That blob is JSON around one base64 string, which
/// escaping grows by a few bytes only, so the rest covers the framing, and a longer
/// response is refused before it is read in full.
const MAX_JOIN_RESPONSE_BYTES: usize = super::sync::protocol::TEAM_BLOB_GROWTH_BUDGET_BYTES + 4_096;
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
    /// Base64 Ed25519 control-plane signing-identity public key of the invitee,
    /// pinned by the admin in the new member's [`TeamMember::signing_identity`]
    /// (ADR 0006).
    #[serde(default)]
    pub signing_identity: String,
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
    /// The channel-bound SAS computed from THIS connection's QUIC exporter once the
    /// join request arrives. The admin's confirm step compares the entered code
    /// against this (not a recomputation), so the verification is bound to the
    /// authenticated channel — defeating MITM and grinding (see [`compute_sas`]).
    pub expected_sas: Option<String>,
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
// SHORT AUTHENTICATION STRING (SAS)
// =============================================================================

/// RFC 5705 exporter label for the invite channel binding.
const SAS_EXPORTER_LABEL: &[u8] = b"fadogen/invite/sas/v1";
/// Domain-separation prefix for the SAS hash.
const SAS_DOMAIN: &[u8] = b"fadogen:invite:sas:v1";

/// Derives this invite connection's channel-binding value — the QUIC TLS exporter
/// (RFC 5705). Both peers of the SAME authenticated QUIC channel derive identical
/// bytes; a man-in-the-middle necessarily holds two distinct channels whose
/// exporters differ. This is what makes the SAS non-grindable and MITM-evident.
fn channel_binding(conn: &Connection) -> Result<[u8; 32]> {
    let mut out = [0u8; 32];
    conn.export_keying_material(&mut out, SAS_EXPORTER_LABEL, &[])
        .map_err(|e| TeamError::Invitation(format!("Channel-binding export failed: {e:?}")))?;
    Ok(out)
}

/// Computes the 6-digit short authentication string both peers compare out-of-band.
///
/// Binding to the QUIC TLS exporter ([`channel_binding`]) makes it non-grindable and
/// MITM-evident: an attacker who relays the invite holds two QUIC channels whose
/// exporters differ, so the two sides' SAS cannot match — and no amount of age-key
/// grinding forces a match, because the binding is fixed by the handshake, not chosen
/// by the invitee. The invitee's age key, signing identity and the invite id are
/// folded in (length-prefixed, so the concatenation is unambiguous) so the value also
/// confirms exactly which identity the admin is about to pin. ~20 bits, single-shot
/// over an authenticated channel within the 5-minute invite window.
pub fn compute_sas(
    channel_binding: &[u8; 32],
    age_pubkey: &str,
    signing_identity: &str,
    invite_id: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(SAS_DOMAIN);
    for part in [
        &channel_binding[..],
        age_pubkey.as_bytes(),
        signing_identity.as_bytes(),
        invite_id.as_bytes(),
    ] {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part);
    }
    let hash = hasher.finalize();
    let val = u32::from_be_bytes([hash[0], hash[1], hash[2], hash[3]]);
    format!("{:06}", val % 1_000_000)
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

    // Channel-bound SAS for THIS connection (RFC 5705 exporter). Computed from the
    // admin's side of the authenticated QUIC channel; the invitee computes the same
    // value on a legitimate single channel, and a man-in-the-middle's two channels
    // yield different bindings → mismatching SAS. Stored so the confirm step compares
    // against it instead of recomputing from attacker-influenceable inputs.
    let expected_sas = match channel_binding(&connection) {
        Ok(binding) => Some(compute_sas(
            &binding,
            &join_request.age_public_key,
            &join_request.signing_identity,
            &invite_id,
        )),
        Err(e) => {
            log::warn!("[Invite] Failed to derive channel binding: {}", e);
            None
        }
    };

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
                invitation.expected_sas = expected_sas;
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
/// `on_sas_ready` runs once the request is on the wire and the channel-bound SAS is
/// known, just before blocking on the response: the caller uses it to surface the
/// 6-digit SAS at the exact moment both peers can compute it. The SAS is also
/// returned alongside the response. Finishing our send stream after reading the
/// response is the receipt ACK the admin waits for.
pub async fn request_join(
    endpoint: &iroh::Endpoint,
    admin_node_id: iroh::EndpointId,
    request: &JoinRequest,
    on_sas_ready: impl FnOnce(&str),
) -> Result<(JoinResponse, String)> {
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

    // The request is on the wire and the QUIC handshake is complete, so both peers
    // can now derive the SAME channel-bound SAS. Surface it the instant it is known.
    let binding = channel_binding(&conn)?;
    let sas = compute_sas(
        &binding,
        &request.age_public_key,
        &request.signing_identity,
        &request.invite_id,
    );
    on_sas_ready(&sas);

    let response_bytes =
        tokio::time::timeout(INVITE_TIMEOUT, recv.read_to_end(MAX_JOIN_RESPONSE_BYTES))
            .await
            .map_err(|_| TeamError::Invitation("Timed out waiting for admin response".into()))?
            .map_err(|e| TeamError::Invitation(format!("Read response failed: {}", e)))?;

    let _ = send.finish();

    let response = serde_json::from_slice(&response_bytes)
        .map_err(|e| TeamError::Invitation(format!("Invalid response: {}", e)))?;
    Ok((response, sas))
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

    /// An endpoint answering any join request with `answer`, as a hostile inviter can.
    #[derive(Debug, Clone)]
    struct Answering(Arc<Vec<u8>>);

    impl ProtocolHandler for Answering {
        async fn accept(&self, connection: Connection) -> std::result::Result<(), AcceptError> {
            let answered = async {
                let (mut send, mut recv) = connection.accept_bi().await?;
                let mut len = [0u8; 4];
                recv.read_exact(&mut len).await?;
                let mut request = vec![0u8; u32::from_be_bytes(len) as usize];
                recv.read_exact(&mut request).await?;
                send.write_all(&self.0).await?;
                send.finish()?;
                let _ = tokio::time::timeout(Duration::from_secs(10), recv.read_to_end(0)).await;
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
            };
            answered.await.map_err(AcceptError::from_boxed)
        }
    }

    #[tokio::test]
    async fn an_answer_longer_than_an_accepted_team_blob_is_refused_before_it_is_parsed() {
        let (admin, _) = crate::domain::teams::sync::loopback_endpoint().await;
        let (joiner, lookup) = crate::domain::teams::sync::loopback_endpoint().await;
        lookup.add_endpoint_info(admin.addr());
        let admin_id = admin.id();
        // An accepted blob is within the growth budget and escapes by a few bytes only, so an
        // answer past that and its framing is never read in full.
        let oversized =
            vec![b' '; super::super::sync::protocol::TEAM_BLOB_GROWTH_BUDGET_BYTES + 4_097];
        let router = iroh::protocol::Router::builder(admin)
            .accept(INVITE_ALPN, Answering(Arc::new(oversized)))
            .spawn();
        let request = JoinRequest {
            age_public_key: "age1joiner".into(),
            signing_identity: String::new(),
            invite_id: "deadbeef".into(),
            display_name: "Joiner".into(),
        };
        let Err(error) = request_join(&joiner, admin_id, &request, |_| {}).await else {
            panic!("the oversized answer was read");
        };
        assert!(
            error.to_string().contains("Read response failed"),
            "{error}"
        );
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn an_accepted_answer_escapes_its_team_blob_by_a_few_bytes_only() {
        let (db, _, team, _) = crate::domain::servers::deployment::shared_tests::setup().await;
        let blob = super::super::repository::TeamRepository::new(db)
            .get_blob(&team)
            .await
            .unwrap()
            .unwrap();
        // The blob is JSON around one base64 string, so the characters its escaping grows do
        // not multiply with its size...
        let escaped = blob
            .chars()
            .filter(|c| matches!(c, '"' | '\\') || c.is_control())
            .count();
        assert!(escaped <= 16, "{escaped} characters to escape");
        // ...and the framing budget covers them with the answer's other fields.
        let answer = JoinResponse::Accepted {
            team_id: team,
            blob: blob.clone(),
            topic_id: "a".repeat(64),
        };
        let framing = serde_json::to_vec(&answer).unwrap().len() - blob.len();
        assert!(
            framing
                <= MAX_JOIN_RESPONSE_BYTES
                    - super::super::sync::protocol::TEAM_BLOB_GROWTH_BUDGET_BYTES
        );
    }

    #[test]
    fn sas_is_deterministic_and_six_digits() {
        let binding = [1u8; 32];
        let a = compute_sas(&binding, "age1abc", "id1", "deadbeef");
        let b = compute_sas(&binding, "age1abc", "id1", "deadbeef");
        assert_eq!(a, b);
        assert_eq!(a.len(), 6);
        assert!(a.chars().all(|c| c.is_ascii_digit()));
    }

    /// The core security property: a man-in-the-middle holds a DIFFERENT QUIC
    /// channel, hence a different exporter binding, so the SAS differs even though
    /// the invitee's keys are identical — the out-of-band comparison catches it,
    /// and no age-key grinding can force a match (the binding is not chosen).
    #[test]
    fn sas_differs_when_channel_binding_differs() {
        let a = compute_sas(&[1u8; 32], "age1abc", "id1", "deadbeef");
        let b = compute_sas(&[2u8; 32], "age1abc", "id1", "deadbeef");
        assert_ne!(a, b);
    }

    #[test]
    fn sas_binds_both_keys_and_invite_id() {
        let binding = [9u8; 32];
        let base = compute_sas(&binding, "age1abc", "id1", "deadbeef");
        assert_ne!(base, compute_sas(&binding, "age1xyz", "id1", "deadbeef"));
        assert_ne!(base, compute_sas(&binding, "age1abc", "id2", "deadbeef"));
        assert_ne!(base, compute_sas(&binding, "age1abc", "id1", "cafebabe"));
    }
}
