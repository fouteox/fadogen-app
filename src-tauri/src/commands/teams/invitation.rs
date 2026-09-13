//! Tauri commands for team invitation ceremony.

use std::time::Instant;

use super::{maybe_broadcast, service_with_key, sync_not_active_error};
use crate::AppState;
use crate::domain::identity;
use crate::domain::teams::crypto;
use crate::domain::teams::envelope;
use crate::domain::teams::error::TeamError;
use crate::domain::teams::invite::{
    self, INVITE_TIMEOUT_SECS, JoinRequest, JoinResponse, PendingInvitation,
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
    pub timeout_secs: u32,
}

/// Creates a compact invitation code for a team (admin side).
#[tauri::command]
#[specta::specta]
pub async fn create_invitation(
    team_id: String,
    state: State<'_, AppState>,
) -> Result<CreatedInvitation> {
    // Snapshot the endpoint id and pending-invitations handle under a short-lived
    // guard, then drop it so the sync lock is never held across DB work (matching
    // `join_team`'s clone-and-drop pattern).
    let (endpoint_id, pending) = {
        let sync_guard = state.sync.read().await;
        let sync = sync_guard.as_ref().ok_or_else(sync_not_active_error)?;
        (sync.endpoint().id(), sync.pending_invitations().clone())
    };

    let service = service_with_key(&state)?;
    let decrypted = service.get_team_payload(&team_id).await?;

    if !decrypted.is_admin {
        return Err(TeamError::NotAdmin("Only admins can create invitations".into()).into());
    }

    let mut invite_id_bytes = [0u8; 4];
    getrandom::fill(&mut invite_id_bytes)
        .map_err(|e| TeamError::Invitation(format!("RNG failed: {}", e)))?;
    let invite_id_hex = hex::encode(invite_id_bytes);

    let code = invite::generate_invite_code(&endpoint_id, &invite_id_bytes);

    pending.write().await.insert(
        invite_id_hex.clone(),
        PendingInvitation {
            team_id,
            join_request: None,
            response_sender: None,
            joiner_endpoint_id: None,
            created_at: Instant::now(),
            expected_sas: None,
        },
    );

    Ok(CreatedInvitation {
        code,
        invite_id: invite_id_hex,
        timeout_secs: INVITE_TIMEOUT_SECS,
    })
}

/// Confirms an invitation after verifying the 6-digit SAS (admin side).
/// On code mismatch, the invitation stays in the HashMap so the admin can retry.
#[tauri::command]
#[specta::specta]
pub async fn confirm_invitation(
    invite_id: String,
    code: String,
    state: State<'_, AppState>,
) -> Result<TeamMember> {
    // Clone the pending-invitations handle out of a short-lived guard, then drop
    // the sync guard. Holding it across `maybe_broadcast` below (which re-acquires
    // `state.sync.read()`) risks a reentrant deadlock against the shutdown writer
    // under tokio's write-preferring RwLock.
    let pending = {
        let sync_guard = state.sync.read().await;
        let sync = sync_guard.as_ref().ok_or_else(sync_not_active_error)?;
        sync.pending_invitations().clone()
    };

    // Phase 1: validate without removing. The expected SAS was computed by the
    // invite handler from THIS connection's QUIC channel binding, so comparing
    // against it (not a recomputation) ties the human-verified code to the
    // authenticated channel — a man-in-the-middle's channel yields a different SAS.
    {
        let map = pending.read().await;
        let invitation = map
            .get(&invite_id)
            .ok_or_else(|| TeamError::Invitation("Unknown invitation".into()))?;

        let expected_code = invitation
            .expected_sas
            .as_deref()
            .ok_or_else(|| TeamError::Invitation("No join request received yet".into()))?;

        if !crypto::constant_time_eq(&code, expected_code) {
            return Err(TeamError::Invitation("Verification code mismatch".into()).into());
        }
    }

    // Phase 2: code correct → remove and process
    let invitation = pending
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
        .add_member(
            &invitation.team_id,
            &join_request.age_public_key,
            &join_request.signing_identity,
            &join_request.display_name,
            TeamRole::Member,
        )
        .await?;

    // The joiner is answered before a team blob peers cannot fetch is reported.
    let broadcast = maybe_broadcast(
        &state,
        &invitation.team_id,
        Some((blob_content.clone(), version)),
    )
    .await;

    let _ = response_sender.send(JoinResponse::Accepted {
        team_id: invitation.team_id.clone(),
        blob: blob_content,
        topic_id,
    });

    if let Some(ref node_id) = invitation.joiner_endpoint_id {
        let peer_repo = PeerRepository::new(state.db.clone());
        if let Err(e) = peer_repo.upsert_peer(&invitation.team_id, node_id).await {
            log::warn!("[Invite] Failed to save joiner peer: {}", e);
        }
    }

    broadcast?;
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

    let endpoint = {
        let sync_guard = state.sync.read().await;
        let sync = sync_guard.as_ref().ok_or_else(sync_not_active_error)?;
        sync.endpoint_clone()
    };

    let secret_key = identity::service::require_private_key()?;
    let public_key = identity::service::derive_public_key(&secret_key)?;

    // Control-plane signing identity, pinned by the admin for this member (the public
    // half of the same keypair the control plane signs ops with).
    let signing_identity = crypto::verifying_key_to_base64(
        &TeamService::signing_keypair_from_secret(&secret_key)?.verifying_key(),
    );

    let invite_id_hex = hex::encode(code_data.invite_id);

    let request = JoinRequest {
        age_public_key: public_key,
        signing_identity,
        invite_id: invite_id_hex,
        display_name,
    };

    // The iroh QUIC connect/stream/framing ceremony lives in the domain; the command
    // supplies the request and surfaces the channel-bound SAS (via the callback) the
    // instant both peers can compute it, then reuses it for the result.
    let emitter = &state.emitter;
    let (response, verification_code) =
        invite::request_join(&endpoint, code_data.node_id, &request, |sas| {
            emitter.emit_serialized(
                events::INVITE_VERIFICATION_CODE,
                &typed_events::InviteVerificationCode {
                    code: sas.to_string(),
                    timeout_secs: INVITE_TIMEOUT_SECS,
                },
            );
        })
        .await?;

    let admin_node_id_str = code_data.node_id.to_string();

    match response {
        JoinResponse::Accepted {
            team_id,
            blob,
            topic_id,
        } => {
            let service = TeamService::new(state.db.clone());

            // First-contact TOFU: the blob arrived over the SAS-authenticated QUIC
            // channel, so derive its genesis op hash and pin it as the control-plane
            // anchor ([`peek_genesis`]), then FULLY verify the blob against that anchor
            // (mandatory — a blob we cannot authenticate must not be joined). Its version
            // seeds the sync tracker.
            let genesis_hash = envelope::peek_genesis(&blob, &secret_key)?;
            let blob_version =
                envelope::decrypt_team_blob(&blob, &secret_key, &genesis_hash)?.version;

            service
                .save_joined_team(&team_id, &blob, &genesis_hash)
                .await?;

            let peer_repo = PeerRepository::new(state.db.clone());
            if let Err(e) = peer_repo.upsert_peer(&team_id, &admin_node_id_str).await {
                log::warn!("[Invite] Failed to save admin peer: {}", e);
            }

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
