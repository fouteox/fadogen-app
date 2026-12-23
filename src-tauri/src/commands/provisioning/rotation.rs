use super::*;

mod generation;
mod keys;
mod lifecycle;
mod tunnel;
use generation::{read_generation, read_until_found, runs_again};
use keys::{retire_keys_phase, revoke_bootstrap_phase, rotate_bootstrap_phase, run_ssh_rotation};
use lifecycle::rotate_server_inner;
use tunnel::rotate_tunnel_phase;

/// What starts a rotation.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RotationTrigger {
    /// A write of the team blob, which a rotation's own progress and failure are
    /// too: it starts nothing that was already tried for the same generation.
    BlobUpdate,
    /// A member removal, a retry by the user, a launch of the app or the end of the
    /// run that held the server's slot.
    Request,
}

impl RotationTrigger {
    /// Whether this trigger starts a rotation, given whether one was already tried for
    /// the same generation.
    fn starts(self, already_tried: bool) -> bool {
        match self {
            Self::BlobUpdate => !already_tried,
            Self::Request => true,
        }
    }
}

/// Spawns a background rotation task for every provisioned server of `team_id`
/// still exposed at the current generation. Each task is single-flighted, so
/// calling this again (after a removal, on resume, or for a retry) never
/// double-runs a server already in flight.
pub(crate) async fn spawn_pending_rotations(
    app: &AppHandle,
    team_id: &str,
    secret_key: &str,
    trigger: RotationTrigger,
) {
    let state = app.state::<AppState>();
    let service = ServerService::new(TeamService::with_key(
        state.db.clone(),
        secret_key.to_string(),
    ));
    match service.servers_needing_rotation(team_id).await {
        Ok(server_ids) => {
            for server_id in server_ids {
                spawn_rotation(
                    app,
                    team_id.to_string(),
                    secret_key.to_string(),
                    server_id,
                    trigger,
                );
            }
        }
        Err(e) => {
            log::warn!(
                "[Rotation] Failed to list servers needing rotation for team {team_id}: {e}"
            );
        }
    }
}

/// Drives pending SSH-key rotations for a SINGLE team if the current identity
/// administers it. Wired to the `team:blob-updated` event so a server that
/// becomes exposed via a sync **merge** (on a device that didn't perform the
/// removal) is rotated without waiting for an app restart. The blob updates a
/// rotation itself emits cannot loop: a server in flight, settled, or already tried
/// for its generation is skipped.
pub(crate) async fn resume_team_rotations(app: AppHandle, team_id: String) {
    let state = app.state::<AppState>();
    let Ok(secret_key) = identity::service::require_private_key() else {
        return;
    };
    // Only an admin can rotate (mutate the blob); skip otherwise.
    let team_service = TeamService::with_key(state.db.clone(), secret_key.clone());
    match team_service.get_team(&team_id).await {
        Ok(team) if team.role == TeamRole::Admin => {
            spawn_pending_rotations(&app, &team_id, &secret_key, RotationTrigger::BlobUpdate).await;
        }
        Ok(_) => {}
        Err(e) => log::debug!("[Rotation] Skipping rotation drive for team {team_id}: {e}"),
    }
}

/// Resumes pending SSH-key rotations across every team the current identity
/// administers, for the device that picks the work back up after a restart (or
/// the first admin online after the one that started it went away). A non-admin
/// holds no signing key and cannot rotate, so its teams are skipped.
pub(crate) async fn resume_pending_rotations(app: AppHandle) {
    let state = app.state::<AppState>();
    let Ok(secret_key) = identity::service::require_private_key() else {
        return;
    };
    let teams = match TeamService::with_key(state.db.clone(), secret_key.clone())
        .list_teams()
        .await
    {
        Ok(teams) => teams,
        Err(e) => {
            log::warn!("[Rotation] Failed to list teams for rotation resume: {e}");
            return;
        }
    };
    for team in teams {
        if team.role == TeamRole::Admin {
            spawn_pending_rotations(&app, &team.id, &secret_key, RotationTrigger::Request).await;
        }
    }
}

/// Spawns the per-server rotation task on the async runtime (fire-and-forget).
pub(super) fn spawn_rotation(
    app: &AppHandle,
    team_id: String,
    secret_key: String,
    server_id: String,
    trigger: RotationTrigger,
) {
    let app = app.clone();
    tauri::async_runtime::spawn(rotate_server(app, team_id, secret_key, server_id, trigger));
}

/// Rotates one server's SSH keypairs in the background, then rotates it again when a
/// member removal advanced the team generation past the one the run targeted, so the
/// just-removed member's freshly deployed key is revoked too. The generation is read
/// before the run takes its slot, so that retrying that read never holds the slot, and
/// again only after [`rotate_server_inner`] returns and its run guard is dropped: a
/// removal persisted up to that read is caught here, including one whose own trigger
/// found the slot still held, and a later one finds the slot free. Both reads retry until
/// they succeed, so that a transient failure never drops the second run, and a trigger that
/// finds a rotation of the server running leaves the server to it before reading anything.
async fn rotate_server(
    app: AppHandle,
    team_id: String,
    secret_key: String,
    server_id: String,
    trigger: RotationTrigger,
) {
    // A rotation of this server in flight reads the generation again once it releases its
    // slot, so a trigger arriving meanwhile has nothing to add.
    let rotating = app
        .state::<AppState>()
        .provisioning
        .lock()
        .get(&server_id)
        .is_some_and(|run| run.rotation);
    if rotating {
        return;
    }
    let Some(target_generation) =
        read_until_found(|| read_generation(&app, &team_id, &secret_key)).await
    else {
        return;
    };
    let attempts = &app.state::<AppState>().rotation_attempts;
    if !trigger.starts(attempts.covers(&server_id, target_generation)) {
        return;
    }
    if rotate_server_inner(&app, &team_id, &secret_key, &server_id, target_generation)
        .await
        .is_none()
    {
        return;
    }
    let generation = read_until_found(|| read_generation(&app, &team_id, &secret_key)).await;
    if runs_again(generation, target_generation) {
        log::info!("[Rotation] Server {server_id} was exposed again by a removal; rotating again");
        spawn_rotation(
            &app,
            team_id,
            secret_key,
            server_id,
            RotationTrigger::Request,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::RotationTrigger;

    #[test]
    fn only_a_request_starts_again_what_was_already_tried() {
        assert!(RotationTrigger::BlobUpdate.starts(false));
        assert!(!RotationTrigger::BlobUpdate.starts(true));
        assert!(RotationTrigger::Request.starts(true));
    }
}
