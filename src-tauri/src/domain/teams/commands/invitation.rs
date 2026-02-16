//! Tauri commands for team invitation ceremony.

use std::time::Instant;

use base64::{engine::general_purpose::STANDARD as BASE64, Engine};

use super::super::crypto;
use super::super::envelope;
use super::super::invite::{
    self, InviteLinkData, JoinRequest, JoinResponse, PendingInvitation, INVITE_ALPN,
};
use super::super::model::{TeamMember, TeamRole};
use super::super::service::TeamService;
use super::super::sync::peers::PeerRepository;
use super::{maybe_broadcast, service_with_key, sync_not_active_error};
use crate::domain::identity;
use crate::error::{AppError, Result};
use crate::shared::constants::events;
use crate::AppState;
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

/// Result of creating an invitation.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CreatedInvitation {
    pub link: String,
    pub invite_id: String,
}

/// Creates an invitation link for a team (admin side).
#[tauri::command]
pub async fn create_invitation(
    team_id: String,
    state: State<'_, AppState>,
) -> Result<CreatedInvitation> {
    let sync_guard = state.sync.read().await;
    let sync = sync_guard
        .as_ref()
        .ok_or_else(sync_not_active_error)?;

    // Get team payload to extract topic_id and verifying_key
    let service = service_with_key(&state)?;
    let decrypted = service.get_team_payload(&team_id).await?;

    if !decrypted.is_admin {
        return Err(AppError::NotAdmin("Only admins can create invitations".into()));
    }

    let topic_id_hex = decrypted.payload.topic_id.as_deref().ok_or_else(|| {
        AppError::InvitationError("Team has no topic_id".into())
    })?;

    let topic_bytes = hex::decode(topic_id_hex)
        .map_err(|e| AppError::InvitationError(format!("Invalid topic_id: {}", e)))?;

    let vk_bytes = BASE64
        .decode(&decrypted.team_verifying_key)
        .map_err(|e| AppError::InvitationError(format!("Invalid verifying key: {}", e)))?;

    // Generate random invite_id
    let mut invite_id_bytes = [0u8; 16];
    getrandom::fill(&mut invite_id_bytes)
        .map_err(|e| AppError::InvitationError(format!("RNG failed: {}", e)))?;
    let invite_id_hex = hex::encode(invite_id_bytes);

    let endpoint_id = sync.endpoint().id().to_string();

    let link_data = InviteLinkData {
        v: 1,
        t: topic_bytes,
        k: vk_bytes,
        i: invite_id_bytes.to_vec(),
        n: endpoint_id,
    };

    let link = invite::generate_invite_link(&link_data)?;

    // Store pending invitation
    sync.pending_invitations().write().await.insert(
        invite_id_hex.clone(),
        PendingInvitation {
            invite_id: invite_id_hex.clone(),
            team_id,
            join_request: None,
            response_sender: None,
            joiner_endpoint_id: None,
            created_at: Instant::now(),
        },
    );

    Ok(CreatedInvitation {
        link,
        invite_id: invite_id_hex,
    })
}

/// Confirms an invitation after verifying the 4-digit code (admin side).
#[tauri::command]
pub async fn confirm_invitation(
    invite_id: String,
    code: String,
    state: State<'_, AppState>,
) -> Result<TeamMember> {
    let sync_guard = state.sync.read().await;
    let sync = sync_guard
        .as_ref()
        .ok_or_else(sync_not_active_error)?;

    // Extract the pending invitation
    let mut pending = sync.pending_invitations().write().await;
    let invitation = pending
        .remove(&invite_id)
        .ok_or_else(|| AppError::InvitationError("Unknown invitation".into()))?;
    drop(pending);

    let join_request = invitation
        .join_request
        .ok_or_else(|| AppError::InvitationError("No join request received yet".into()))?;

    let response_sender = invitation.response_sender.ok_or_else(|| {
        AppError::InvitationError("No response channel available".into())
    })?;

    // Verify code
    let expected_code =
        invite::compute_verification_code(&join_request.age_public_key, &invite_id);

    if !crypto::constant_time_eq(&code, &expected_code) {
        let _ = response_sender.send(JoinResponse::Rejected {
            reason: "Verification code mismatch".into(),
        });
        return Err(AppError::InvitationError(
            "Verification code mismatch".into(),
        ));
    }

    // Single decryption: get topic_id and add member in one pass
    let service = service_with_key(&state)?;
    let decrypted = service.get_team_payload(&invitation.team_id).await?;
    let topic_id = decrypted.payload.topic_id.clone().unwrap_or_default();

    let (member, (blob_content, version)) = service
        .add_member_with_decrypted(
            &invitation.team_id,
            &decrypted,
            &join_request.age_public_key,
            &join_request.display_name,
            TeamRole::Member,
        )
        .await?;

    maybe_broadcast(&state, &invitation.team_id, Some((blob_content.clone(), version))).await;

    // Include our relay URL so the joiner can reach us for gossip
    let our_relay = sync.endpoint().addr().relay_urls().next().map(|u| u.to_string());

    // Extract joiner's relay URL from the join request
    let joiner_relay = join_request.relay_url;

    let _ = response_sender.send(JoinResponse::Accepted {
        team_id: invitation.team_id.clone(),
        blob: blob_content,
        topic_id,
        relay_url: our_relay,
    });

    // Save the joiner's endpoint ID as a peer with their relay URL
    if let Some(ref node_id) = invitation.joiner_endpoint_id {
        let peer_repo = PeerRepository::new(state.db.clone());
        if let Err(e) = peer_repo
            .upsert_peer(&invitation.team_id, node_id, joiner_relay.as_deref())
            .await
        {
            log::warn!("[Invite] Failed to save joiner peer: {}", e);
        }
    }

    Ok(member)
}

/// Cancels a pending invitation (admin side).
#[tauri::command]
pub async fn cancel_invitation(
    invite_id: String,
    state: State<'_, AppState>,
) -> Result<()> {
    let sync_guard = state.sync.read().await;
    let sync = sync_guard
        .as_ref()
        .ok_or_else(sync_not_active_error)?;

    if let Some(invitation) = sync.pending_invitations().write().await.remove(&invite_id) {
        if let Some(sender) = invitation.response_sender {
            let _ = sender.send(JoinResponse::Rejected {
                reason: "Invitation cancelled by admin".into(),
            });
        }
    }

    Ok(())
}

/// Result type for the join_team command, returned to frontend.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct JoinTeamResult {
    pub verification_code: String,
}

/// Joins a team using an invitation link (invitee side).
/// This command is long-running: it connects to the admin, sends a join request,
/// then waits for the admin's decision.
#[tauri::command]
pub async fn join_team(
    invite_link: String,
    display_name: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<JoinTeamResult> {
    let link_data = invite::parse_invite_link(&invite_link)?;

    if link_data.v != 1 {
        return Err(AppError::InvitationError(format!(
            "Unsupported invite version: {}",
            link_data.v
        )));
    }

    // Clone the endpoint and memory_lookup (Arc-backed) and release the lock immediately
    let (endpoint, memory_lookup) = {
        let sync_guard = state.sync.read().await;
        let sync = sync_guard.as_ref().ok_or_else(sync_not_active_error)?;
        (sync.endpoint_clone(), sync.memory_lookup().clone())
    };

    // Get our AGE public key
    let secret_key = identity::service::require_private_key()?;
    let public_key = identity::service::derive_public_key(&secret_key)?;

    let invite_id_hex = hex::encode(&link_data.i);

    // Compute verification code
    let verification_code = invite::compute_verification_code(&public_key, &invite_id_hex);

    // Parse admin's EndpointId and connect (no lock held during network I/O)
    let admin_id: iroh::EndpointId = link_data
        .n
        .parse()
        .map_err(|e| AppError::InvitationError(format!("Invalid admin node ID: {}", e)))?;

    let conn = endpoint
        .connect(admin_id, INVITE_ALPN)
        .await
        .map_err(|e| AppError::InvitationError(format!("Failed to connect to admin: {}", e)))?;

    // Open bidirectional stream
    let (mut send, mut recv) = conn
        .open_bi()
        .await
        .map_err(|e| AppError::InvitationError(format!("Failed to open stream: {}", e)))?;

    // Send join request (include our relay URL so the admin can reach us for gossip)
    let our_relay = endpoint.addr().relay_urls().next().map(|u| u.to_string());
    let request = JoinRequest {
        age_public_key: public_key.clone(),
        invite_id: invite_id_hex.clone(),
        display_name: display_name.clone(),
        relay_url: our_relay,
    };

    let request_bytes = serde_json::to_vec(&request)
        .map_err(|e| AppError::InvitationError(format!("Serialize failed: {}", e)))?;

    send.write_all(&(request_bytes.len() as u32).to_be_bytes())
        .await
        .map_err(|e| AppError::InvitationError(format!("Write length failed: {}", e)))?;

    send.write_all(&request_bytes)
        .await
        .map_err(|e| AppError::InvitationError(format!("Write failed: {}", e)))?;

    // Emit verification code event for the UI
    let _ = app.emit(
        events::INVITE_VERIFICATION_CODE,
        serde_json::json!({ "code": &verification_code }),
    );

    // Wait for response (with timeout — no lock held during the wait)
    let response_bytes = tokio::time::timeout(
        invite::INVITE_TIMEOUT,
        recv.read_to_end(65_536),
    )
    .await
    .map_err(|_| AppError::InvitationError("Timed out waiting for admin response".into()))?
    .map_err(|e| AppError::InvitationError(format!("Read response failed: {}", e)))?;

    // ACK: signal receipt to admin by finishing our send stream
    let _ = send.finish();

    let response: JoinResponse = serde_json::from_slice(&response_bytes)
        .map_err(|e| AppError::InvitationError(format!("Invalid response: {}", e)))?;

    match response {
        JoinResponse::Accepted {
            team_id,
            blob,
            topic_id,
            relay_url: admin_relay,
        } => {
            // Save the team locally via service layer
            let vk_b64 = BASE64.encode(&link_data.k);
            let service = TeamService::new(state.db.clone());
            service
                .save_joined_team(&team_id, &blob, &vk_b64)
                .await?;

            // Extract the real blob version for anti-replay tracking
            let blob_version = envelope::decrypt_team_blob(&blob, &secret_key, Some(&vk_b64))
                .map(|d| d.version)
                .unwrap_or(1);

            // Save the admin as a peer with their relay URL
            let peer_repo = PeerRepository::new(state.db.clone());
            if let Err(e) = peer_repo
                .upsert_peer(&team_id, &link_data.n, admin_relay.as_deref())
                .await
            {
                log::warn!("[Invite] Failed to save admin peer: {}", e);
            }

            // Add admin to MemoryLookup so iroh can dial them for gossip
            if let Ok(admin_id) = link_data.n.parse::<iroh::EndpointId>() {
                let mut addr = iroh::EndpointAddr::new(admin_id);
                if let Some(ref url) = admin_relay {
                    if let Ok(relay) = url.parse() {
                        addr = addr.with_relay_url(relay);
                    }
                }
                memory_lookup.add_endpoint_info(addr);
            }

            // Re-acquire lock only for gossip subscription
            if !topic_id.is_empty() {
                let sync_guard = state.sync.read().await;
                if let Some(sync) = sync_guard.as_ref() {
                    if let Err(e) =
                        sync.subscribe_new_team(&app, &state.db, &team_id, &topic_id, blob_version, &secret_key)
                            .await
                    {
                        log::warn!(
                            "[Invite] Failed to subscribe to team {}: {}",
                            team_id,
                            e
                        );
                    }
                }
            }

            let _ = app.emit(
                events::INVITE_JOIN_ACCEPTED,
                serde_json::json!({ "teamId": &team_id }),
            );

            Ok(JoinTeamResult { verification_code })
        }
        JoinResponse::Rejected { reason } => {
            let _ = app.emit(
                events::INVITE_JOIN_REJECTED,
                serde_json::json!({ "reason": &reason }),
            );

            Err(AppError::InvitationError(format!(
                "Invitation rejected: {}",
                reason
            )))
        }
    }
}
