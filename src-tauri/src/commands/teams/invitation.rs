//! Tauri commands for team invitation ceremony.

use std::time::Instant;

use super::{maybe_broadcast, service_with_key, sync_not_active_error};
use crate::AppState;
use crate::domain::identity;
use crate::domain::teams::crypto;
use crate::domain::teams::envelope;
use crate::domain::teams::error::TeamError;
use crate::domain::teams::invite::{
    self, INVITE_ALPN, INVITE_TIMEOUT, JoinRequest, JoinResponse, PendingInvitation,
};
use crate::domain::teams::model::{TeamMember, TeamRole};
use crate::domain::teams::service::TeamService;
use crate::domain::teams::sync::peers::PeerRepository;
use crate::error::Result;
use crate::shared::constants::events;
use crate::shared::events as typed_events;
use serde::Serialize;
use tauri::State;

/// Result of creating an invitation.
#[derive(Serialize, Clone, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CreatedInvitation {
    pub code: String,
    pub invite_id: String,
    pub timeout_secs: u64,
}

/// Creates a compact invitation code for a team (admin side).
#[tauri::command]
#[specta::specta]
pub async fn create_invitation(
    team_id: String,
    state: State<'_, AppState>,
) -> Result<CreatedInvitation> {
    let sync_guard = state.sync.read().await;
    let sync = sync_guard.as_ref().ok_or_else(sync_not_active_error)?;

    let service = service_with_key(&state)?;
    let decrypted = service.get_team_payload(&team_id).await?;

    if !decrypted.is_admin {
        return Err(TeamError::NotAdmin("Only admins can create invitations".into()).into());
    }

    let mut invite_id_bytes = [0u8; 4];
    getrandom::fill(&mut invite_id_bytes)
        .map_err(|e| TeamError::Invitation(format!("RNG failed: {}", e)))?;
    let invite_id_hex = hex::encode(invite_id_bytes);

    let endpoint_id = sync.endpoint().id();
    let code = invite::generate_invite_code(&endpoint_id, &invite_id_bytes);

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
        code,
        invite_id: invite_id_hex,
        timeout_secs: INVITE_TIMEOUT.as_secs(),
    })
}

/// Confirms an invitation after verifying the 4-digit code (admin side).
/// On code mismatch, the invitation stays in the HashMap so the admin can retry.
#[tauri::command]
#[specta::specta]
pub async fn confirm_invitation(
    invite_id: String,
    code: String,
    state: State<'_, AppState>,
) -> Result<TeamMember> {
    let sync_guard = state.sync.read().await;
    let sync = sync_guard.as_ref().ok_or_else(sync_not_active_error)?;

    // Phase 1: validate under write lock without removing
    {
        let pending = sync.pending_invitations().read().await;
        let invitation = pending
            .get(&invite_id)
            .ok_or_else(|| TeamError::Invitation("Unknown invitation".into()))?;

        let join_request = invitation
            .join_request
            .as_ref()
            .ok_or_else(|| TeamError::Invitation("No join request received yet".into()))?;

        let expected_code =
            invite::compute_verification_code(&join_request.age_public_key, &invite_id);

        if !crypto::constant_time_eq(&code, &expected_code) {
            return Err(TeamError::Invitation("Verification code mismatch".into()).into());
        }
    }

    // Phase 2: code correct → remove and process
    let invitation = sync
        .pending_invitations()
        .write()
        .await
        .remove(&invite_id)
        .ok_or_else(|| TeamError::Invitation("Invitation disappeared".into()))?;

    let join_request = invitation
        .join_request
        .ok_or_else(|| TeamError::Invitation("No join request received yet".into()))?;

    let response_sender = invitation
        .response_sender
        .ok_or_else(|| TeamError::Invitation("No response channel available".into()))?;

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

    maybe_broadcast(
        &state,
        &invitation.team_id,
        Some((blob_content.clone(), version)),
    )
    .await;

    let our_relay = sync
        .endpoint()
        .addr()
        .relay_urls()
        .next()
        .map(|u| u.to_string());

    let _ = response_sender.send(JoinResponse::Accepted {
        team_id: invitation.team_id.clone(),
        blob: blob_content,
        topic_id,
        relay_url: our_relay,
        verifying_key: decrypted.team_verifying_key.clone(),
    });

    if let Some(ref node_id) = invitation.joiner_endpoint_id {
        let peer_repo = PeerRepository::new(state.db.clone());
        if let Err(e) = peer_repo.upsert_peer(&invitation.team_id, node_id).await {
            log::warn!("[Invite] Failed to save joiner peer: {}", e);
        }
    }

    Ok(member)
}

/// Cancels a pending invitation (admin side).
#[tauri::command]
#[specta::specta]
pub async fn cancel_invitation(invite_id: String, state: State<'_, AppState>) -> Result<()> {
    let sync_guard = state.sync.read().await;
    let sync = sync_guard.as_ref().ok_or_else(sync_not_active_error)?;

    if let Some(invitation) = sync.pending_invitations().write().await.remove(&invite_id)
        && let Some(sender) = invitation.response_sender
    {
        let _ = sender.send(JoinResponse::Rejected {
            reason: "Invitation cancelled by admin".into(),
        });
    }

    Ok(())
}

/// Result type for the join_team command, returned to frontend.
#[derive(Serialize, Clone, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct JoinTeamResult {
    pub verification_code: String,
}

/// Joins a team using a compact invitation code (invitee side).
/// This command is long-running: it connects to the admin, sends a join request,
/// then waits for the admin's decision.
#[tauri::command]
#[specta::specta]
pub async fn join_team(
    invite_code: String,
    display_name: String,
    state: State<'_, AppState>,
) -> Result<JoinTeamResult> {
    let code_data = invite::parse_invite_code(&invite_code)?;

    let (endpoint, memory_lookup) = {
        let sync_guard = state.sync.read().await;
        let sync = sync_guard.as_ref().ok_or_else(sync_not_active_error)?;
        (sync.endpoint_clone(), sync.memory_lookup().clone())
    };

    let secret_key = identity::service::require_private_key()?;
    let public_key = identity::service::derive_public_key(&secret_key)?;

    let invite_id_hex = hex::encode(code_data.invite_id);

    let verification_code = invite::compute_verification_code(&public_key, &invite_id_hex);

    let conn = endpoint
        .connect(code_data.node_id, INVITE_ALPN)
        .await
        .map_err(|e| TeamError::Invitation(format!("Failed to connect to admin: {}", e)))?;

    let (mut send, mut recv) = conn
        .open_bi()
        .await
        .map_err(|e| TeamError::Invitation(format!("Failed to open stream: {}", e)))?;

    let our_relay = endpoint.addr().relay_urls().next().map(|u| u.to_string());
    let request = JoinRequest {
        age_public_key: public_key,
        invite_id: invite_id_hex,
        display_name,
        relay_url: our_relay,
    };

    let request_bytes = serde_json::to_vec(&request)
        .map_err(|e| TeamError::Invitation(format!("Serialize failed: {}", e)))?;

    send.write_all(&(request_bytes.len() as u32).to_be_bytes())
        .await
        .map_err(|e| TeamError::Invitation(format!("Write length failed: {}", e)))?;

    send.write_all(&request_bytes)
        .await
        .map_err(|e| TeamError::Invitation(format!("Write failed: {}", e)))?;

    let emitter = &state.emitter;
    emitter.emit_serialized(
        events::INVITE_VERIFICATION_CODE,
        &typed_events::InviteVerificationCode {
            code: verification_code.clone(),
            timeout_secs: INVITE_TIMEOUT.as_secs(),
        },
    );

    let response_bytes = tokio::time::timeout(invite::INVITE_TIMEOUT, recv.read_to_end(65_536))
        .await
        .map_err(|_| TeamError::Invitation("Timed out waiting for admin response".into()))?
        .map_err(|e| TeamError::Invitation(format!("Read response failed: {}", e)))?;

    let _ = send.finish();

    let response: JoinResponse = serde_json::from_slice(&response_bytes)
        .map_err(|e| TeamError::Invitation(format!("Invalid response: {}", e)))?;

    let admin_node_id_str = code_data.node_id.to_string();

    match response {
        JoinResponse::Accepted {
            team_id,
            blob,
            topic_id,
            relay_url: admin_relay,
            verifying_key,
        } => {
            let service = TeamService::new(state.db.clone());
            service
                .save_joined_team(&team_id, &blob, &verifying_key)
                .await?;

            let blob_version =
                envelope::decrypt_team_blob(&blob, &secret_key, Some(&verifying_key))
                    .map(|d| d.version)
                    .unwrap_or_else(|e| {
                        log::warn!("[Invite] Could not decrypt joined blob for version: {e}");
                        1
                    });

            let peer_repo = PeerRepository::new(state.db.clone());
            if let Err(e) = peer_repo.upsert_peer(&team_id, &admin_node_id_str).await {
                log::warn!("[Invite] Failed to save admin peer: {}", e);
            }

            let mut addr = iroh::EndpointAddr::new(code_data.node_id);
            if let Some(ref url) = admin_relay
                && let Ok(relay) = url.parse()
            {
                addr = addr.with_relay_url(relay);
            }
            memory_lookup.add_endpoint_info(addr);

            if !topic_id.is_empty() {
                let sync_guard = state.sync.read().await;
                if let Some(sync) = sync_guard.as_ref()
                    && let Err(e) = sync
                        .on_team_joined(
                            emitter,
                            &state.db,
                            &team_id,
                            &topic_id,
                            blob_version,
                            &secret_key,
                        )
                        .await
                {
                    log::warn!("[Invite] Failed to sync joined team {}: {}", team_id, e);
                }
            }

            emitter.emit_serialized(
                events::INVITE_JOIN_ACCEPTED,
                &typed_events::InviteJoinAccepted {
                    team_id: team_id.clone(),
                },
            );

            Ok(JoinTeamResult { verification_code })
        }
        JoinResponse::Rejected { reason } => {
            emitter.emit_serialized(
                events::INVITE_JOIN_REJECTED,
                &typed_events::InviteJoinRejected {
                    reason: reason.clone(),
                },
            );

            Err(TeamError::Invitation(format!("Invitation rejected: {}", reason)).into())
        }
    }
}
