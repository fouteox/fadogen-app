//! Tauri commands for team invitation ceremony.

use super::{maybe_broadcast, service_and_key, service_with_key, sync_not_active_error};
use crate::AppState;
use crate::domain::identity;
use crate::domain::teams::crypto;
use crate::domain::teams::error::TeamError;
use crate::domain::teams::invite::{
    self, INVITE_TIMEOUT_SECS, JoinIdentity, JoinOffer, JoinResponse,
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

    pending.open(&invite_id_hex, team_id);

    Ok(CreatedInvitation {
        code,
        invite_id: invite_id_hex,
        timeout_secs: INVITE_TIMEOUT_SECS,
    })
}

/// Confirms an invitation after verifying the 6-digit SAS (admin side).
/// On code mismatch, the invitation stays pending so the admin can retry.
#[tauri::command]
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
    let invitation = pending.confirm(&invite_id, &code)?;

    let service = service_with_key(&state)?;
    let decrypted = service.get_team_payload(&invitation.team_id).await?;
    let topic_id = decrypted.payload.topic_id.clone().unwrap_or_default();

    let (member, (blob_content, version)) = service
        .add_member(
            &invitation.team_id,
            &invitation.identity.age_public_key,
            &invitation.identity.signing_identity,
            &invitation.identity.display_name,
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

    let _ = invitation.response_sender.send(JoinResponse::Accepted {
        team_id: invitation.team_id.clone(),
        blob: blob_content,
        topic_id,
    });

    let peer_repo = PeerRepository::new(state.db.clone());
    if let Err(e) = peer_repo
        .upsert_peer(&invitation.team_id, &invitation.endpoint_id)
        .await
    {
        log::warn!("[Invite] Failed to save joiner peer: {}", e);
    }

    broadcast?;
    Ok(member)
}

/// Cancels a pending invitation (admin side).
#[tauri::command]
pub async fn cancel_invitation(invite_id: String, state: State<'_, AppState>) -> Result<()> {
    let sync_guard = state.sync.read().await;
    let sync = sync_guard.as_ref().ok_or_else(sync_not_active_error)?;

    sync.pending_invitations().cancel(&invite_id);
    Ok(())
}

/// Asks to join a team using a compact invitation code (invitee side), and returns the id
/// of the team received, which [`confirm_join`] joins.
/// This command is long-running: it connects to the admin, then waits for their decision.
#[tauri::command]
pub async fn join_team(
    invite_code: String,
    display_name: String,
    state: State<'_, AppState>,
) -> Result<String> {
    let code_data = invite::parse_invite_code(&invite_code)?;

    let endpoint = {
        let sync_guard = state.sync.read().await;
        let sync = sync_guard.as_ref().ok_or_else(sync_not_active_error)?;
        sync.endpoint_clone()
    };

    let secret_key = identity::service::require_private_key()?;
    let identity = JoinIdentity {
        age_public_key: identity::service::derive_public_key(&secret_key)?,
        // Control-plane signing identity, pinned by the admin for this member (the public
        // half of the same keypair the control plane signs ops with).
        signing_identity: crypto::verifying_key_to_base64(
            &TeamService::signing_keypair_from_secret(&secret_key)?.verifying_key(),
        ),
        display_name,
    };

    let emitter = &state.emitter;
    let response = invite::request_join(&endpoint, &code_data, &identity, |sas, timeout_secs| {
        emitter.emit_serialized(
            events::INVITE_VERIFICATION_CODE,
            &typed_events::InviteVerificationCode {
                code: sas.to_string(),
                timeout_secs,
            },
        );
    })
    .await?;

    match response {
        JoinResponse::Accepted {
            team_id,
            blob,
            topic_id,
        } => Ok(state.join_offers.hold(JoinOffer {
            team_id,
            blob,
            topic_id,
            admin_endpoint_id: code_data.node_id.to_string(),
        })),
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

/// Joins the team [`join_team`] received, once the user confirms that the admin who
/// invited them accepted their code. Returns the id of the team.
#[tauri::command]
pub async fn confirm_join(offer_id: String, state: State<'_, AppState>) -> Result<String> {
    let offer = state
        .join_offers
        .take(&offer_id)
        .ok_or_else(|| TeamError::Invitation("Unknown invitation".into()))?;
    let team_id = offer.team_id;
    let (service, secret_key) = service_and_key(&state)?;
    let blob_version = service.save_joined_team(&team_id, &offer.blob).await?;

    let peer_repo = PeerRepository::new(state.db.clone());
    if let Err(e) = peer_repo
        .upsert_peer(&team_id, &offer.admin_endpoint_id)
        .await
    {
        log::warn!("[Invite] Failed to save admin peer: {}", e);
    }

    if !offer.topic_id.is_empty()
        && let Some(sync) = state.sync.read().await.as_ref()
        && let Err(e) = sync
            .on_team_joined(
                &state.emitter,
                &state.db,
                &team_id,
                &offer.topic_id,
                blob_version,
                &secret_key,
            )
            .await
    {
        log::warn!("[Invite] Failed to sync joined team {}: {}", team_id, e);
    }
    Ok(team_id)
}
