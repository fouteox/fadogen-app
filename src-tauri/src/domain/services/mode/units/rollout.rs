use super::files::{consume_deposit_token, create_secrets, deposit_files, mounted_secrets};
use super::*;

/// One file the batched deposit is about to write, tied back to its Unit.
struct PendingDeposit {
    file_name: String,
    content: String,
    /// Whether the rendering differs from the host reference copy: a
    /// changed standalone container is restarted, an unchanged one merely
    /// started.
    changed: bool,
    /// Index of the owning Unit in the caller's slice.
    unit_index: usize,
}

/// What a rollout actually applied, so the callers can decide what may be
/// marked as reconciled.
#[derive(Debug)]
pub struct DepositOutcome {
    /// File names whose remote write failed: their reference copies did not
    /// advance, and a pod owning any of them must not be marked applied,
    /// its restart may have recycled the surviving old definition.
    pub failed_files: std::collections::HashSet<String>,
    /// First per-Unit failure (a failed write or start), surfaced once the
    /// rollout completed.
    pub first_failure: Option<ServiceError>,
}

/// Deposits `units` in the Machine and starts what the deposit owns:
/// reference copy in `reference_dir`, every file written in ONE
/// `podman machine ssh` (a `sh` script of concatenated heredocs on standard
/// input, issue #58), one `daemon-reload`, then one grouped start of the
/// Units whose service the deposit starts (see [`Unit::started_on_deposit`])
///, never a pod: systemd alone brings the enabled pods back (ADR 0017).
/// Re-running is idempotent: files are overwritten in place, so the startup
/// redeposit converges on the same state without touching a running service
///, except a standalone container whose rendering changed since its
/// reference copy, which is restarted so the new definition actually runs
/// (ADR 0015).
///
/// `remote_inventory`, the pre-deposit Quadlet directory listing, when the
/// caller read one, short-circuits the write of a Unit whose reference
/// copy already records the exact rendering AND whose file the Machine
/// actually holds (the `write_if_changed` precedent of the Caddy module):
/// the copy only ever advances after a confirmed remote write, so an
/// identical copy proves the remote content, while presence must come from
/// the listing, a recreated Machine lost the file without touching the
/// copy. With no listing (`None`) nothing is short-circuited. When every
/// file is skipped, the `daemon-reload` is skipped too: systemd has
/// nothing new to read.
///
/// A failed batch write fails every file OF THE BATCH, none of their
/// copies advances, none of their containers is started, but does not
/// block the skipped Units: their services are still driven, and the
/// per-Unit failures come back inside the [`DepositOutcome`]. Only a
/// broken boundary aborts the rollout as an `Err`.
pub async fn deposit_and_start(
    podman: &impl PodmanPort,
    units: &[Unit],
    reference_dir: &Path,
    remote_inventory: Option<&std::collections::HashSet<String>>,
) -> Result<DepositOutcome> {
    std::fs::create_dir_all(reference_dir)?;

    let mut outcome = DepositOutcome {
        failed_files: std::collections::HashSet::new(),
        first_failure: None,
    };
    let mut to_start = Vec::new();
    // (service, file name, content) of the standalone units whose rendering
    // differs from their reference copy: a cold boot or a previous session
    // may have such a service active on the recorded rendering, and `start`
    // on an active service replaces nothing, a release-bumped tag would
    // keep the old image running indefinitely. They are restarted instead
    // (the ADR 0015 reconciliation, applied to the standalone containers),
    // and their copy only advances once the restart succeeded: an advanced
    // copy would read as unchanged on the next launch after a failed
    // restart and demote the pending gesture to a no-op start. A missing or unreadable
    // copy is pending too: an earlier rollout may have started the service
    // and then failed to write the copy, so what the active container runs
    // is unknowable, and a `restart` on a stopped service is just a start.
    let mut to_restart: Vec<(String, String, String)> = Vec::new();
    let mut deposited = Vec::new();
    let mut batch: Vec<PendingDeposit> = Vec::new();
    // A standing (or unreadable) in-flight token invalidates the whole
    // short-circuit, fail-closed: a batch that died mid-write can have
    // left a truncated remote file behind an unchanged copy, and only a
    // full redeposit reconfirms the remote content.
    let remote_inventory = match reference_dir.join(DEPOSIT_PENDING_TOKEN).try_exists() {
        Ok(false) => remote_inventory,
        Ok(true) => {
            log::warn!("[Units] A previous deposit was interrupted: every file is redeposited");
            None
        }
        Err(e) => {
            log::warn!("[Units] Deposit token unreadable ({e}): every file is redeposited");
            None
        }
    };
    for (index, unit) in units.iter().enumerate() {
        let content = unit.render();
        let file_name = unit.file_name();
        let changed = std::fs::read_to_string(reference_dir.join(&file_name))
            .map_or(true, |copy| copy != content);
        let present_remotely = remote_inventory.is_some_and(|listing| listing.contains(&file_name));
        if !changed && present_remotely {
            // Nothing to write on either side; an unchanged standalone
            // container is still started, `start` is the idempotent
            // launch gesture, a no-op where it already runs.
            if unit.started_on_deposit() {
                to_start.push(unit.service_name());
            }
            continue;
        }
        batch.push(PendingDeposit {
            file_name,
            content,
            changed,
            unit_index: index,
        });
    }
    // A secret lives in the Engine's storage, outside the Quadlet directory
    // the listing reads: a reset of that storage loses it while every file
    // stays in place. The secrets of every Unit handed here are created,
    // whether its file is written or skipped, so no file names a secret
    // the Engine lacks.
    let secrets = mounted_secrets(units);
    let mut secrets_unconfirmed = false;
    let deposit_attempted = !batch.is_empty();
    if deposit_attempted {
        let files: Vec<(&str, &str)> = batch
            .iter()
            .map(|pending| (pending.file_name.as_str(), pending.content.as_str()))
            .collect();
        let mut batch_succeeded = false;
        match deposit_files(podman, &secrets, &files, reference_dir).await {
            Ok(()) => {
                batch_succeeded = true;
                for pending in batch {
                    let unit = &units[pending.unit_index];
                    if unit.started_on_deposit() && pending.changed {
                        to_restart.push((unit.service_name(), pending.file_name, pending.content));
                    } else {
                        if unit.started_on_deposit() {
                            to_start.push(unit.service_name());
                        }
                        deposited.push((pending.file_name, pending.content));
                    }
                }
            }
            Err(failure @ ServiceError::UnitFailed { .. }) => {
                // One write, one failure: nothing OF THE BATCH is
                // confirmed, so every batched file stays pending, its
                // copy untouched, its container not started.
                outcome
                    .failed_files
                    .extend(batch.into_iter().map(|pending| pending.file_name));
                outcome.first_failure.get_or_insert(failure);
                secrets_unconfirmed = true;
            }
            Err(boundary) => return Err(boundary),
        }
        daemon_reload(podman).await?;
        if batch_succeeded {
            consume_deposit_token(reference_dir);
        }
    } else if !secrets.is_empty() {
        match create_secrets(podman, &secrets).await {
            Ok(()) => {}
            Err(failure @ ServiceError::UnitFailed { .. }) => {
                outcome.first_failure.get_or_insert(failure);
                secrets_unconfirmed = true;
            }
            Err(boundary) => return Err(boundary),
        }
    }
    if secrets_unconfirmed {
        // A container created without its secret fails to start: a Unit
        // mounting one is not confirmed, skipped file included, and its
        // container is not started.
        for unit in units.iter().filter(|unit| !unit.secrets().is_empty()) {
            outcome.failed_files.insert(unit.file_name());
            let service = unit.service_name();
            to_start.retain(|started| *started != service);
        }
    }

    // The reference copy is the record of what systemd actually applied
    // (the change detection compares against it): it only advances once the
    // remote write succeeded AND the daemon-reload made the generator read
    // it, a copy written earlier would classify a transiently failed
    // rollout as applied and skip the reconciliation restart on the next
    // launch. The copies are also the stop inventory of every gesture that
    // switches a pod off, so a failed host write is best-effort collected
    // into the outcome (the caller must not start a pod the inventory
    // misses) instead of abandoning the remaining copies.
    for (file_name, content) in deposited {
        if let Err(e) = write_atomically(&reference_dir.join(&file_name), &content) {
            log::error!("[Units] Reference copy {file_name} not written: {e}");
            outcome
                .first_failure
                .get_or_insert(ServiceError::UnitFailed {
                    name: file_name.clone(),
                    detail: format!("reference copy not written: {e}"),
                });
            outcome.failed_files.insert(file_name);
        }
    }

    match start_services(podman, &to_start).await {
        Ok(()) => {}
        Err(failure @ ServiceError::UnitFailed { .. }) => {
            outcome.first_failure.get_or_insert(failure);
        }
        Err(boundary) => return Err(boundary),
    }
    for (service, file_name, content) in &to_restart {
        match restart_services(podman, std::slice::from_ref(service)).await {
            Ok(()) => {
                // The reconciliation is done: the copy may record it.
                if let Err(e) = write_atomically(&reference_dir.join(file_name), content) {
                    log::error!("[Units] Reference copy {file_name} not written: {e}");
                    outcome
                        .first_failure
                        .get_or_insert(ServiceError::UnitFailed {
                            name: file_name.clone(),
                            detail: format!("reference copy not written: {e}"),
                        });
                    outcome.failed_files.insert(file_name.clone());
                }
            }
            Err(failure @ ServiceError::UnitFailed { .. }) => {
                outcome.first_failure.get_or_insert(failure);
            }
            Err(boundary) => return Err(boundary),
        }
    }
    Ok(outcome)
}
