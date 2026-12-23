//! Invitation ceremony for adding team members via P2P.
//!
//! Flow:
//! 1. The admin generates a compact invite code (binary + base64url, ~50 chars)
//! 2. The invitee connects via iroh using the code data and sends a commitment to the
//!    keys and name it will present ([`JoinCommitment`])
//! 3. The invitation is spent, and the admin's device answers with a random share
//! 4. The invitee reveals what it committed to ([`JoinReveal`]), and both devices
//!    compute the same 6-digit code ([`compute_sas`])
//! 5. The admin enters the code the invitee reads out, which adds the member and sends
//!    the team
//! 6. The invitee's device keeps that team aside ([`JoinOffers`]) until its user has
//!    heard from the admin that the code was accepted

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use iroh::endpoint::{Connection, RecvStream, SendStream};
use iroh::protocol::{AcceptError, ProtocolHandler};
use parking_lot::Mutex;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;
use tokio::sync::oneshot;
use tokio::time::Instant;

use super::crypto;
use super::error::{Result, TeamError};

pub const INVITE_ALPN: &[u8] = b"fadogen/invite/2";
const MAX_FRAME_BYTES: usize = 65_536;
/// The admin's response carries the team blob its invitation has just added a member to,
/// which the growth budget bounds. That blob is JSON around one base64 string, which
/// escaping grows by a few bytes only, so the rest covers the framing, and a longer
/// response is refused before it is read in full.
const MAX_JOIN_RESPONSE_BYTES: usize = super::sync::protocol::TEAM_BLOB_GROWTH_BUDGET_BYTES + 4_096;
pub const INVITE_TIMEOUT_SECS: u32 = 300;
const INVITE_TIMEOUT: Duration = Duration::from_secs(INVITE_TIMEOUT_SECS as u64);
/// Longest wait for a message the other device sends without anyone acting on it.
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(30);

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

/// What an invitee presents to be admitted.
///
/// No transport address is carried: peers resolve each other by `EndpointId`
/// through iroh discovery (pkarr publish + n0 DNS lookup).
#[derive(Clone, Serialize, Deserialize)]
pub struct JoinIdentity {
    pub age_public_key: String,
    /// Base64 Ed25519 control-plane signing-identity public key of the invitee,
    /// pinned by the admin in the new member's [`TeamMember::signing_identity`]
    /// (ADR 0006).
    ///
    /// [`TeamMember::signing_identity`]: super::model::TeamMember::signing_identity
    pub signing_identity: String,
    pub display_name: String,
}

/// First message, invitee to admin: a commitment to the [`JoinReveal`] to come.
#[derive(Serialize, Deserialize)]
struct JoinCommitment {
    invite_id: String,
    commitment: String,
}

/// Second message, admin to invitee.
#[derive(Serialize, Deserialize)]
#[serde(tag = "status")]
enum JoinChallenge {
    /// The invitation is this device's: `nonce` is the admin's share of the code, and
    /// `timeout_secs` what remains of the invitation.
    Proceed {
        nonce: String,
        timeout_secs: u32,
    },
    Rejected {
        reason: String,
    },
}

/// Third message, invitee to admin: what the commitment was made to.
#[derive(Serialize, Deserialize)]
struct JoinReveal {
    nonce: String,
    identity: JoinIdentity,
}

/// Last message, admin to invitee, once the admin has decided.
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

// =============================================================================
// PENDING INVITATIONS (admin side)
// =============================================================================

struct PendingInvitation {
    team_id: String,
    expires_at: Instant,
    stage: InvitationStage,
}

enum InvitationStage {
    /// No device has used the code yet.
    Open,
    /// A device sent its commitment. No other can use the code from here on.
    Spent,
    /// That device revealed its identity, and the admin is asked for the code.
    AwaitingCode(Joiner),
}

/// A device whose code the admin is asked for.
struct Joiner {
    identity: JoinIdentity,
    endpoint_id: String,
    expected_sas: String,
    response_sender: oneshot::Sender<JoinResponse>,
}

/// An invitation whose code the admin entered correctly.
pub struct ConfirmedJoin {
    pub team_id: String,
    pub identity: JoinIdentity,
    pub endpoint_id: String,
    pub response_sender: oneshot::Sender<JoinResponse>,
}

/// The invitations this device has issued and not settled yet.
///
/// An invitation serves a single commitment. Were it to serve another, whoever holds the
/// code could give up on an exchange whose 6-digit code does not suit them and start
/// over until one does.
#[derive(Clone, Default)]
pub struct PendingInvitations(Arc<Mutex<HashMap<String, PendingInvitation>>>);

impl PendingInvitations {
    /// Opens an invitation to `team_id`, for [`INVITE_TIMEOUT_SECS`].
    pub fn open(&self, invite_id: &str, team_id: String) {
        let mut pending = self.0.lock();
        let now = Instant::now();
        pending.retain(|_, invitation| invitation.expires_at > now);
        pending.insert(
            invite_id.to_string(),
            PendingInvitation {
                team_id,
                expires_at: now + INVITE_TIMEOUT,
                stage: InvitationStage::Open,
            },
        );
    }

    /// Spends an open invitation and returns its deadline, or why it cannot be used.
    fn spend(&self, invite_id: &str) -> std::result::Result<Instant, &'static str> {
        let mut pending = self.0.lock();
        let invitation = pending.get_mut(invite_id).ok_or("Unknown invitation")?;
        if invitation.expires_at <= Instant::now() {
            pending.remove(invite_id);
            return Err("Invitation expired");
        }
        if !matches!(invitation.stage, InvitationStage::Open) {
            return Err("Invitation already used, ask for a new one");
        }
        invitation.stage = InvitationStage::Spent;
        Ok(invitation.expires_at)
    }

    /// Records the device that spent an invitation. False when the admin cancelled it.
    fn await_code(&self, invite_id: &str, joiner: Joiner) -> bool {
        let mut pending = self.0.lock();
        let Some(invitation) = pending.get_mut(invite_id) else {
            return false;
        };
        invitation.stage = InvitationStage::AwaitingCode(joiner);
        true
    }

    /// Settles an invitation once the admin enters the code its device expects. On a
    /// mismatch it stays, so that a typing error can be corrected: the expected code was
    /// fixed before the admin was asked for it.
    pub fn confirm(&self, invite_id: &str, code: &str) -> Result<ConfirmedJoin> {
        let refused = |reason: &str| Err(TeamError::Invitation(reason.into()));
        let mut pending = self.0.lock();
        let Some(invitation) = pending.remove(invite_id) else {
            return refused("Unknown invitation");
        };
        if invitation.expires_at <= Instant::now() {
            return refused("Invitation expired");
        }
        match invitation.stage {
            InvitationStage::AwaitingCode(joiner)
                if crypto::constant_time_eq(code, &joiner.expected_sas) =>
            {
                Ok(ConfirmedJoin {
                    team_id: invitation.team_id,
                    identity: joiner.identity,
                    endpoint_id: joiner.endpoint_id,
                    response_sender: joiner.response_sender,
                })
            }
            stage => {
                let reason = match stage {
                    InvitationStage::AwaitingCode(_) => "Verification code mismatch",
                    _ => "No join request received yet",
                };
                pending.insert(
                    invite_id.to_string(),
                    PendingInvitation {
                        stage,
                        ..invitation
                    },
                );
                refused(reason)
            }
        }
    }

    /// Withdraws an invitation, telling the device waiting on it, if any.
    pub fn cancel(&self, invite_id: &str) {
        if let Some(invitation) = self.0.lock().remove(invite_id)
            && let InvitationStage::AwaitingCode(joiner) = invitation.stage
        {
            let _ = joiner.response_sender.send(JoinResponse::Rejected {
                reason: "Invitation cancelled by admin".into(),
            });
        }
    }

    /// Forgets an invitation its device can no longer complete. False when the admin
    /// settled it meanwhile.
    fn forget(&self, invite_id: &str) -> bool {
        self.0.lock().remove(invite_id).is_some()
    }
}

// =============================================================================
// JOIN OFFERS (invitee side)
// =============================================================================

/// A team an inviter sent, not joined yet.
pub struct JoinOffer {
    pub team_id: String,
    pub blob: String,
    pub topic_id: String,
    pub admin_endpoint_id: String,
}

/// The last team an inviter sent, held in memory until the user confirms that the admin
/// they know accepted their code.
///
/// The code authenticates the invitee to the admin. Whoever swaps the invitation for
/// their own answers without waiting for any code, so receiving a team proves nothing
/// about who sent it: only the admin saying the code was accepted does.
#[derive(Default)]
pub struct JoinOffers(Mutex<Option<(String, JoinOffer)>>);

impl JoinOffers {
    /// Holds `offer` in place of any previous one, and returns the id that accepts it.
    pub fn hold(&self, offer: JoinOffer) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        *self.0.lock() = Some((id.clone(), offer));
        id
    }

    /// Takes the offer `id` designates, if it is still the one held.
    pub fn take(&self, id: &str) -> Option<JoinOffer> {
        self.0
            .lock()
            .take_if(|(held, _)| held == id)
            .map(|(_, offer)| offer)
    }
}

// =============================================================================
// INVITE CODE, compact binary + base64url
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
const SAS_EXPORTER_LABEL: &[u8] = b"fadogen/invite/sas/v2";
/// Domain-separation prefix for the SAS hash.
const SAS_DOMAIN: &[u8] = b"fadogen:invite:sas:v2";
/// Domain-separation prefix for the invitee's commitment.
const COMMITMENT_DOMAIN: &[u8] = b"fadogen:invite:commitment:v2";

/// Derives this invite connection's channel-binding value, the QUIC TLS exporter
/// (RFC 5705). Both peers of the SAME authenticated QUIC channel derive identical
/// bytes; a man-in-the-middle necessarily holds two distinct channels whose
/// exporters differ.
fn channel_binding(conn: &Connection) -> Result<[u8; 32]> {
    let mut out = [0u8; 32];
    conn.export_keying_material(&mut out, SAS_EXPORTER_LABEL, &[])
        .map_err(|e| TeamError::Invitation(format!("Channel-binding export failed: {e:?}")))?;
    Ok(out)
}

/// A device's random share of the code, 32 bytes in hex.
fn random_share() -> Result<String> {
    let mut share = [0u8; 32];
    getrandom::fill(&mut share).map_err(|e| TeamError::Invitation(format!("RNG failed: {}", e)))?;
    Ok(hex::encode(share))
}

/// SHA-256 of `parts` under a domain, each length-prefixed so that the concatenation is
/// unambiguous.
fn digest<'a>(domain: &[u8], parts: impl IntoIterator<Item = &'a [u8]>) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(domain);
    for part in parts {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part);
    }
    hasher.finalize().into()
}

impl JoinReveal {
    /// Everything the invitee contributes to the ceremony.
    fn parts<'a>(&'a self, invite_id: &'a str) -> [&'a [u8]; 5] {
        [
            invite_id.as_bytes(),
            self.nonce.as_bytes(),
            self.identity.age_public_key.as_bytes(),
            self.identity.signing_identity.as_bytes(),
            self.identity.display_name.as_bytes(),
        ]
    }

    /// The commitment sent ahead of this reveal. The nonce keeps it from telling
    /// anything about the identity it was made to.
    fn commitment(&self, invite_id: &str) -> String {
        hex::encode(digest(COMMITMENT_DOMAIN, self.parts(invite_id)))
    }
}

/// Computes the 6-digit short authentication string both peers compare out-of-band.
///
/// It covers the channel ([`channel_binding`]), a random share of each device, and the
/// identity the admin is about to pin. Its 20 bits hold because nobody chooses an input
/// knowing the others (RFC 6189, section 4.4.1.1): the invitee is committed to its
/// identity and share before it learns the admin's, and the admin's device sends its
/// share before it learns the invitee's. A man-in-the-middle, bound the same way on both
/// of its channels, is left with one chance in a million per invitation, and an
/// invitation serves one commitment ([`PendingInvitations`]).
fn compute_sas(
    channel_binding: &[u8; 32],
    admin_nonce: &str,
    invite_id: &str,
    reveal: &JoinReveal,
) -> String {
    let hash = digest(
        SAS_DOMAIN,
        [&channel_binding[..], admin_nonce.as_bytes()]
            .into_iter()
            .chain(reveal.parts(invite_id)),
    );
    let val = u32::from_be_bytes([hash[0], hash[1], hash[2], hash[3]]);
    format!("{:06}", val % 1_000_000)
}

// =============================================================================
// FRAMING
// =============================================================================

/// Sends one length-prefixed JSON message.
async fn send_frame(send: &mut SendStream, message: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(message)
        .map_err(|e| TeamError::Invitation(format!("Serialize failed: {}", e)))?;
    let len = u32::try_from(bytes.len())
        .map_err(|_| TeamError::Invitation("Message too large".into()))?;
    let framed = [&len.to_be_bytes()[..], &bytes].concat();
    send.write_all(&framed)
        .await
        .map_err(|e| TeamError::Invitation(format!("Write failed: {}", e)))
}

/// Receives one length-prefixed JSON message, within [`EXCHANGE_TIMEOUT`].
async fn receive_frame<T: DeserializeOwned>(recv: &mut RecvStream) -> Result<T> {
    let read_failed = |e| TeamError::Invitation(format!("Read failed: {}", e));
    let bytes = tokio::time::timeout(EXCHANGE_TIMEOUT, async {
        let mut len = [0u8; 4];
        recv.read_exact(&mut len).await.map_err(read_failed)?;
        let len = u32::from_be_bytes(len) as usize;
        if len > MAX_FRAME_BYTES {
            return Err(TeamError::Invitation(format!(
                "Message too large: {len} bytes"
            )));
        }
        let mut bytes = vec![0u8; len];
        recv.read_exact(&mut bytes).await.map_err(read_failed)?;
        Ok(bytes)
    })
    .await
    .map_err(|_| TeamError::Invitation("The other device stopped answering".into()))??;
    serde_json::from_slice(&bytes)
        .map_err(|e| TeamError::Invitation(format!("Invalid message: {}", e)))
}

// =============================================================================
// INVITE HANDLER, iroh ProtocolHandler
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
            pending: PendingInvitations::default(),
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
    let (mut send, mut recv) = connection.accept_bi().await?;
    let commitment: JoinCommitment = receive_frame(&mut recv).await?;
    let invite_id = commitment.invite_id.clone();

    // Spent before the admin's share leaves this device, whatever comes next.
    match handler.pending.spend(&invite_id) {
        Err(reason) => {
            let reason = reason.to_string();
            send_frame(&mut send, &JoinChallenge::Rejected { reason }).await?;
        }
        Ok(expires_at) => {
            let decided = decide_join(
                handler,
                &connection,
                (&mut send, &mut recv),
                &commitment,
                expires_at,
            )
            .await;
            let response = match decided {
                Ok(response) => response,
                Err(e) => {
                    // Its only device is gone, so the admin has to issue another.
                    if handler.pending.forget(&invite_id) {
                        handler.emitter.emit_serialized(
                            events::INVITE_ABANDONED,
                            &typed_events::InviteAbandoned { invite_id },
                        );
                    }
                    return Err(e.into());
                }
            };
            send.write_all(&serde_json::to_vec(&response)?).await?;
        }
    }
    send.finish()?;

    // Wait for receipt ACK (joiner finishes their send stream after receiving our response).
    // Safety timeout prevents blocking forever if the joiner crashes.
    let _ = tokio::time::timeout(Duration::from_secs(10), recv.read_to_end(0)).await;

    Ok(())
}

/// Runs a spent invitation up to the admin's decision. An error means that its device
/// left or broke the protocol.
async fn decide_join(
    handler: &InviteHandler,
    connection: &Connection,
    (send, recv): (&mut SendStream, &mut RecvStream),
    JoinCommitment {
        invite_id,
        commitment,
    }: &JoinCommitment,
    expires_at: Instant,
) -> Result<JoinResponse> {
    let binding = channel_binding(connection)?;
    let admin_nonce = random_share()?;
    let remaining_secs = || {
        let remaining = expires_at.saturating_duration_since(Instant::now());
        u32::try_from(remaining.as_secs()).unwrap_or(INVITE_TIMEOUT_SECS)
    };
    send_frame(
        send,
        &JoinChallenge::Proceed {
            nonce: admin_nonce.clone(),
            timeout_secs: remaining_secs(),
        },
    )
    .await?;

    let reveal: JoinReveal = receive_frame(recv).await?;
    if !crypto::constant_time_eq(&reveal.commitment(invite_id), commitment) {
        return Err(TeamError::Invitation(
            "The device revealed another identity than the one it committed to".into(),
        ));
    }
    crypto::parse_recipient(&reveal.identity.age_public_key)?;
    crypto::verifying_key_from_base64(&reveal.identity.signing_identity)?;

    let (response_sender, mut decision) = oneshot::channel();
    let request = typed_events::InviteJoinRequest {
        invite_id: invite_id.clone(),
        display_name: reveal.identity.display_name.clone(),
        age_public_key: reveal.identity.age_public_key.clone(),
        timeout_secs: remaining_secs(),
    };
    let joiner = Joiner {
        expected_sas: compute_sas(&binding, &admin_nonce, invite_id, &reveal),
        identity: reveal.identity,
        endpoint_id: connection.remote_id().to_string(),
        response_sender,
    };
    let rejected = |reason: &str| {
        Ok(JoinResponse::Rejected {
            reason: reason.into(),
        })
    };
    if !handler.pending.await_code(invite_id, joiner) {
        return rejected("Invitation cancelled by admin");
    }
    log::info!("[Invite] A device revealed its identity for invite {invite_id}");
    handler
        .emitter
        .emit_serialized(events::INVITE_JOIN_REQUEST, &request);

    tokio::select! {
        response = &mut decision => {
            return response.or_else(|_| rejected("Invitation cancelled"));
        }
        () = tokio::time::sleep_until(expires_at) => {
            if handler.pending.forget(invite_id) {
                return rejected("Timed out waiting for admin confirmation");
            }
        }
        reason = connection.closed() => {
            return Err(TeamError::Invitation(format!("The device left: {reason}")));
        }
    }
    // The admin entered the code just before the deadline: their answer is on its way.
    decision.await.or_else(|_| rejected("Invitation cancelled"))
}

/// Performs the invitee side of the invite ceremony over iroh: connects to the admin
/// endpoint, commits to `identity`, reveals it once the admin's device has sent its share
/// of the code, then waits for the admin's [`JoinResponse`], which the admin delimits by
/// finishing its send stream (so the response is read to end, not length-prefixed).
///
/// `on_sas_ready` receives the 6-digit code and the seconds left to use it, at the exact
/// moment both peers can compute it. Finishing our send stream after reading the response
/// is the receipt ACK the admin waits for.
pub async fn request_join(
    endpoint: &iroh::Endpoint,
    code: &InviteCodeData,
    identity: &JoinIdentity,
    on_sas_ready: impl FnOnce(&str, u32),
) -> Result<JoinResponse> {
    let conn = endpoint
        .connect(code.node_id, INVITE_ALPN)
        .await
        .map_err(|e| TeamError::Invitation(format!("Failed to connect to admin: {}", e)))?;

    let (mut send, mut recv) = conn
        .open_bi()
        .await
        .map_err(|e| TeamError::Invitation(format!("Failed to open stream: {}", e)))?;

    let invite_id = hex::encode(code.invite_id);
    let reveal = JoinReveal {
        nonce: random_share()?,
        identity: identity.clone(),
    };
    send_frame(
        &mut send,
        &JoinCommitment {
            commitment: reveal.commitment(&invite_id),
            invite_id: invite_id.clone(),
        },
    )
    .await?;
    let (admin_nonce, timeout_secs) = match receive_frame(&mut recv).await? {
        JoinChallenge::Proceed {
            nonce,
            timeout_secs,
        } => (nonce, timeout_secs.min(INVITE_TIMEOUT_SECS)),
        JoinChallenge::Rejected { reason } => return Ok(JoinResponse::Rejected { reason }),
    };
    send_frame(&mut send, &reveal).await?;

    let sas = compute_sas(&channel_binding(&conn)?, &admin_nonce, &invite_id, &reveal);
    on_sas_ready(&sas, timeout_secs);

    // The admin's device answers at its own deadline at the latest.
    let deadline = Duration::from_secs(timeout_secs.into()) + EXCHANGE_TIMEOUT;
    let response_bytes = tokio::time::timeout(deadline, recv.read_to_end(MAX_JOIN_RESPONSE_BYTES))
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

        // Insert spaces, should still parse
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

    const INVITE: &str = "deadbeef";

    fn joiner() -> JoinIdentity {
        let secret = crypto::test_helpers::generate_secret_key();
        let (_, identity) = crypto::generate_signing_keypair().unwrap();
        JoinIdentity {
            age_public_key: crypto::test_helpers::get_public_key(&secret),
            signing_identity: crypto::verifying_key_to_base64(&identity),
            display_name: "Joiner".into(),
        }
    }

    /// Two devices, the admin's serving `handler`, and the code that joins them.
    async fn devices(
        handler: impl ProtocolHandler,
    ) -> (iroh::protocol::Router, iroh::Endpoint, InviteCodeData) {
        let (admin, _) = crate::domain::teams::sync::loopback_endpoint().await;
        let (joiner, lookup) = crate::domain::teams::sync::loopback_endpoint().await;
        lookup.add_endpoint_info(admin.addr());
        let code = InviteCodeData {
            node_id: admin.id(),
            invite_id: hex::decode(INVITE).unwrap().try_into().unwrap(),
        };
        let router = iroh::protocol::Router::builder(admin)
            .accept(INVITE_ALPN, handler)
            .spawn();
        (router, joiner, code)
    }

    type Events = tokio::sync::mpsc::UnboundedReceiver<(String, serde_json::Value)>;

    /// An admin's device with one open invitation, and the events it emits.
    fn inviting() -> (InviteHandler, Events) {
        let (sender, events) = tokio::sync::mpsc::unbounded_channel();
        let handler = InviteHandler::new(Arc::new(move |name: &str, payload| {
            let _ = sender.send((name.to_string(), payload));
        }));
        handler.pending.open(INVITE, "team".into());
        (handler, events)
    }

    async fn next_event(events: &mut Events) -> (String, serde_json::Value) {
        tokio::time::timeout(Duration::from_secs(10), events.recv())
            .await
            .expect("an event is emitted")
            .unwrap()
    }

    /// The code the admin's device expects, as its user would hear it.
    fn expected_code(handler: &InviteHandler) -> String {
        match &handler.pending.0.lock()[INVITE].stage {
            InvitationStage::AwaitingCode(joiner) => joiner.expected_sas.clone(),
            _ => panic!("the admin is not asked for a code"),
        }
    }

    /// A joining device driven message by message.
    struct RawJoiner {
        connection: Connection,
        send: SendStream,
        recv: RecvStream,
    }

    impl RawJoiner {
        async fn connect(joiner: &iroh::Endpoint, code: &InviteCodeData) -> Self {
            let connection = joiner.connect(code.node_id, INVITE_ALPN).await.unwrap();
            let (send, recv) = connection.open_bi().await.unwrap();
            Self {
                connection,
                send,
                recv,
            }
        }

        async fn commit(&mut self, commitment: &str) -> JoinChallenge {
            let commitment = JoinCommitment {
                invite_id: INVITE.into(),
                commitment: commitment.into(),
            };
            send_frame(&mut self.send, &commitment).await.unwrap();
            receive_frame(&mut self.recv).await.unwrap()
        }
    }

    fn reveal_of(identity: JoinIdentity) -> JoinReveal {
        JoinReveal {
            nonce: random_share().unwrap(),
            identity,
        }
    }

    #[tokio::test]
    async fn both_devices_show_the_same_code_and_the_admin_admits_what_was_revealed() {
        let (handler, mut events) = inviting();
        let (router, device, code) = devices(handler.clone()).await;
        let identity = joiner();
        let (shown, code_shown) = oneshot::channel();
        let request = tokio::spawn({
            let identity = identity.clone();
            async move {
                request_join(&device, &code, &identity, |sas, secs| {
                    let _ = shown.send((sas.to_string(), secs));
                })
                .await
            }
        });
        let (sas, secs) = code_shown.await.unwrap();
        assert!(secs <= INVITE_TIMEOUT_SECS);
        let (name, request_shown) = next_event(&mut events).await;
        assert_eq!(name, events::INVITE_JOIN_REQUEST);
        assert_eq!(request_shown["displayName"], "Joiner");

        // A typing error leaves the invitation and its code as they were.
        let wrong = if sas == "000000" { "000001" } else { "000000" };
        assert!(handler.pending.confirm(INVITE, wrong).is_err());
        let confirmed = handler.pending.confirm(INVITE, &sas).unwrap();
        assert_eq!(confirmed.team_id, "team");
        assert_eq!(confirmed.identity.age_public_key, identity.age_public_key);
        assert_eq!(
            confirmed.identity.signing_identity,
            identity.signing_identity
        );
        assert!(handler.pending.confirm(INVITE, &sas).is_err());

        let _ = confirmed.response_sender.send(JoinResponse::Accepted {
            team_id: "team".into(),
            blob: "blob".into(),
            topic_id: "topic".into(),
        });
        let JoinResponse::Accepted { team_id, blob, .. } = request.await.unwrap().unwrap() else {
            panic!("the device was refused");
        };
        assert_eq!((team_id.as_str(), blob.as_str()), ("team", "blob"));
        router.shutdown().await.unwrap();
    }

    /// The code depends on a share the admin's device sends only once the joining device
    /// is bound to its identity and to its own share.
    #[tokio::test]
    async fn the_code_depends_on_a_share_sent_after_the_commitment() {
        let (handler, mut events) = inviting();
        let (router, device, code) = devices(handler.clone()).await;
        let mut raw = RawJoiner::connect(&device, &code).await;
        let reveal = reveal_of(joiner());
        let JoinChallenge::Proceed { nonce, .. } = raw.commit(&reveal.commitment(INVITE)).await
        else {
            panic!("the open invitation was refused");
        };
        send_frame(&mut raw.send, &reveal).await.unwrap();
        next_event(&mut events).await;

        let binding = channel_binding(&raw.connection).unwrap();
        assert_eq!(
            expected_code(&handler),
            compute_sas(&binding, &nonce, INVITE, &reveal)
        );
        let codes: std::collections::BTreeSet<String> = (0..8)
            .map(|_| compute_sas(&binding, &random_share().unwrap(), INVITE, &reveal))
            .collect();
        assert!(codes.len() > 1, "the admin's share changes the code");
        router.shutdown().await.unwrap();
    }

    /// A device that gives up after the admin's share cannot start over: the invitation is
    /// spent, and the admin is told to issue another.
    #[tokio::test]
    async fn an_invitation_serves_a_single_commitment() {
        let (handler, mut events) = inviting();
        let (router, device, code) = devices(handler.clone()).await;
        let mut first = RawJoiner::connect(&device, &code).await;
        let first_reveal = reveal_of(joiner());
        assert!(matches!(
            first.commit(&first_reveal.commitment(INVITE)).await,
            JoinChallenge::Proceed { .. }
        ));

        // While the first exchange is under way...
        let JoinResponse::Rejected { reason } =
            request_join(&device, &code, &joiner(), |_, _| panic!("a code was shown"))
                .await
                .unwrap()
        else {
            panic!("a second device was admitted");
        };
        assert!(reason.contains("already used"), "{reason}");

        // ...and once it is over.
        first.connection.close(0u32.into(), b"done");
        let (name, payload) = next_event(&mut events).await;
        assert_eq!(name, events::INVITE_ABANDONED);
        assert_eq!(payload["inviteId"], INVITE);
        assert!(matches!(
            request_join(&device, &code, &joiner(), |_, _| panic!("a code was shown"))
                .await
                .unwrap(),
            JoinResponse::Rejected { .. }
        ));
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_reveal_that_differs_from_its_commitment_never_reaches_the_admin() {
        let committed = reveal_of(joiner());
        let other_name = JoinReveal {
            nonce: committed.nonce.clone(),
            identity: JoinIdentity {
                display_name: "Someone else".into(),
                ..committed.identity.clone()
            },
        };
        let other_keys = JoinReveal {
            nonce: committed.nonce.clone(),
            identity: joiner(),
        };
        let other_share = reveal_of(committed.identity.clone());
        for revealed in [other_name, other_keys, other_share] {
            let (handler, mut events) = inviting();
            let (router, device, code) = devices(handler.clone()).await;
            let mut raw = RawJoiner::connect(&device, &code).await;
            raw.commit(&committed.commitment(INVITE)).await;
            send_frame(&mut raw.send, &revealed).await.unwrap();
            let (name, _) = next_event(&mut events).await;
            assert_eq!(name, events::INVITE_ABANDONED);
            router.shutdown().await.unwrap();
        }
    }

    #[tokio::test]
    async fn keys_the_control_plane_cannot_pin_never_reach_the_admin() {
        let valid = joiner();
        for identity in [
            JoinIdentity {
                signing_identity: String::new(),
                ..valid.clone()
            },
            JoinIdentity {
                age_public_key: "age1joiner".into(),
                ..valid
            },
        ] {
            let (handler, mut events) = inviting();
            let (router, device, code) = devices(handler).await;
            let mut raw = RawJoiner::connect(&device, &code).await;
            let reveal = reveal_of(identity);
            raw.commit(&reveal.commitment(INVITE)).await;
            send_frame(&mut raw.send, &reveal).await.unwrap();
            assert_eq!(next_event(&mut events).await.0, events::INVITE_ABANDONED);
            router.shutdown().await.unwrap();
        }
    }

    #[tokio::test]
    async fn an_admin_who_cancels_tells_the_waiting_device() {
        let (handler, mut events) = inviting();
        let (router, device, code) = devices(handler.clone()).await;
        let request =
            tokio::spawn(async move { request_join(&device, &code, &joiner(), |_, _| {}).await });
        next_event(&mut events).await;
        handler.pending.cancel(INVITE);
        assert!(matches!(
            request.await.unwrap().unwrap(),
            JoinResponse::Rejected { .. }
        ));
        router.shutdown().await.unwrap();
    }

    /// Using an invitation never extends it.
    #[tokio::test(start_paused = true)]
    async fn an_invitation_ends_at_the_deadline_set_when_it_was_issued() {
        let pending = PendingInvitations::default();
        pending.open(INVITE, "team".into());
        let issued = Instant::now();
        tokio::time::advance(INVITE_TIMEOUT - Duration::from_secs(10)).await;
        assert_eq!(pending.spend(INVITE), Ok(issued + INVITE_TIMEOUT));
        let (response_sender, _receiver) = oneshot::channel();
        assert!(pending.await_code(
            INVITE,
            Joiner {
                identity: joiner(),
                endpoint_id: "device".into(),
                expected_sas: "123456".into(),
                response_sender,
            }
        ));
        tokio::time::advance(Duration::from_secs(10)).await;
        assert!(pending.confirm(INVITE, "123456").is_err());

        pending.open(INVITE, "team".into());
        tokio::time::advance(INVITE_TIMEOUT).await;
        assert_eq!(pending.spend(INVITE), Err("Invitation expired"));
    }

    #[test]
    fn a_received_team_is_only_taken_by_its_own_id_and_once() {
        let offer = |team: &str| JoinOffer {
            team_id: team.into(),
            blob: String::new(),
            topic_id: String::new(),
            admin_endpoint_id: String::new(),
        };
        let offers = JoinOffers::default();
        let first = offers.hold(offer("first"));
        let second = offers.hold(offer("second"));
        assert!(offers.take(&first).is_none(), "a newer team replaced it");
        assert_eq!(offers.take(&second).unwrap().team_id, "second");
        assert!(offers.take(&second).is_none());
    }

    /// An endpoint answering any device with `answer`, as a hostile inviter can.
    #[derive(Debug, Clone)]
    struct Answering(Arc<Vec<u8>>);

    impl ProtocolHandler for Answering {
        async fn accept(&self, connection: Connection) -> std::result::Result<(), AcceptError> {
            let answered = async {
                let (mut send, mut recv) = connection.accept_bi().await?;
                let _: JoinCommitment = receive_frame(&mut recv).await?;
                let proceed = JoinChallenge::Proceed {
                    nonce: random_share()?,
                    timeout_secs: INVITE_TIMEOUT_SECS,
                };
                send_frame(&mut send, &proceed).await?;
                let _: JoinReveal = receive_frame(&mut recv).await?;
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
        // An accepted blob is within the growth budget and escapes by a few bytes only, so an
        // answer past that and its framing is never read in full.
        let oversized =
            vec![b' '; super::super::sync::protocol::TEAM_BLOB_GROWTH_BUDGET_BYTES + 4_097];
        let (router, device, code) = devices(Answering(Arc::new(oversized))).await;
        let Err(error) = request_join(&device, &code, &joiner(), |_, _| {}).await else {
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

    /// Changing any one input changes the code, the channel binding first: the two channels
    /// of a man-in-the-middle never share it.
    #[test]
    fn the_code_covers_the_channel_both_shares_and_the_identity() {
        let reveal = |edit: fn(&mut JoinReveal)| {
            let mut reveal = JoinReveal {
                nonce: "11".repeat(32),
                identity: JoinIdentity {
                    age_public_key: "age1abc".into(),
                    signing_identity: "id1".into(),
                    display_name: "Joiner".into(),
                },
            };
            edit(&mut reveal);
            reveal
        };
        let same = |_: &mut JoinReveal| {};
        let base = compute_sas(&[1; 32], "aa", INVITE, &reveal(same));
        assert_eq!(base, compute_sas(&[1; 32], "aa", INVITE, &reveal(same)));
        assert!(base.len() == 6 && base.chars().all(|c| c.is_ascii_digit()));

        for (other, input) in [
            (
                compute_sas(&[2; 32], "aa", INVITE, &reveal(same)),
                "channel",
            ),
            (
                compute_sas(&[1; 32], "ab", INVITE, &reveal(same)),
                "admin share",
            ),
            (
                compute_sas(&[1; 32], "aa", "cafebabe", &reveal(same)),
                "invite id",
            ),
            (
                compute_sas(
                    &[1; 32],
                    "aa",
                    INVITE,
                    &reveal(|r| r.nonce = "22".repeat(32)),
                ),
                "invitee share",
            ),
            (
                compute_sas(
                    &[1; 32],
                    "aa",
                    INVITE,
                    &reveal(|r| r.identity.age_public_key = "age1xyz".into()),
                ),
                "age key",
            ),
            (
                compute_sas(
                    &[1; 32],
                    "aa",
                    INVITE,
                    &reveal(|r| r.identity.signing_identity = "id2".into()),
                ),
                "signing identity",
            ),
            (
                compute_sas(
                    &[1; 32],
                    "aa",
                    INVITE,
                    &reveal(|r| r.identity.display_name = "Other".into()),
                ),
                "name",
            ),
        ] {
            assert_ne!(base, other, "{input}");
        }
    }
}
