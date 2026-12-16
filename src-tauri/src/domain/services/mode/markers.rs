//! Durable reconciliation markers shared by startup and explicit project switches.

use std::{fs, io, path::Path};

fn mark(root: &Path, name: &str) -> io::Result<()> {
    fs::create_dir_all(root)?;
    fs::write(root.join(name), "#")
}

fn clear(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Host-side token recording that a launch could not read the pre-deposit
/// Quadlet inventory. The boot-participation information for that launch is
/// lost for good, the next launch reads a complete, post-deposit inventory,
/// so the pending reconciliation error is re-persisted at every later
/// launch until a full Container switch clears the token: its explicit
/// start gestures repair any pod the lost boot left down, without the app
/// ever restarting a manually stopped pod on its own (ADR 0017, review of
/// PR #63). The `.marker` extension keeps it out of every Unit-file scan.
const INVENTORY_UNREAD_MARKER: &str = "inventory-unread.marker";

/// Records that this launch could not read the pre-deposit inventory.
pub fn mark_inventory_unread(reference_dir: &Path) -> io::Result<()> {
    mark(reference_dir, INVENTORY_UNREAD_MARKER)
}

/// Whether a previous launch left the inventory-unread token behind. An
/// indeterminate read is an error, never "absent": collapsing it would let
/// the launch report clean while a pod that missed its boot stays down for
/// good (review of PR #63).
pub fn inventory_unread(reference_dir: &Path) -> io::Result<bool> {
    reference_dir.join(INVENTORY_UNREAD_MARKER).try_exists()
}

/// Clears the token: a full Container switch ran its start gestures.
fn clear_inventory_unread(reference_dir: &Path) -> io::Result<()> {
    clear(&reference_dir.join(INVENTORY_UNREAD_MARKER))
}
/// Host-side token recording that an explicit OFF gesture deposited OFF
/// but could not stop the pod, and BOTH ON reversions failed too: the copy
/// and the flag then agree on OFF, so nothing else remembers the missing
/// stop, the next bulk reconciliation would try-restart the running pod
/// and mark it applied. The token routes it through the replayed-OFF stop
/// instead, and is consumed by that successful stop (review of PR #63).
fn stop_pending_file_name(slug: &str) -> String {
    format!("fadogen-{slug}.stop-pending")
}

pub fn mark_stop_pending(reference_dir: &Path, slug: &str) -> io::Result<()> {
    mark(reference_dir, &stop_pending_file_name(slug))
}

/// An indeterminate read is an error, never "absent": collapsing it would
/// demote a required OFF stop back to try-restart (review of PR #63).
pub fn stop_pending(reference_dir: &Path, slug: &str) -> io::Result<bool> {
    reference_dir
        .join(stop_pending_file_name(slug))
        .try_exists()
}

pub fn clear_stop_pending(reference_dir: &Path, slug: &str) -> io::Result<()> {
    clear(&reference_dir.join(stop_pending_file_name(slug)))
}

/// Settles the durable Machine tokens after a container reconciliation
/// pass (ADR 0025).
///
/// A pass that ended with a failure keeps BOTH: a stale token only
/// re-schedules idempotent gestures at the next launch, where a consumed
/// one would strand a pod the failure left down (issue #67). A pass that
/// settled cleanly consumes the machine-boot token, every owed boot
/// gesture ran, was legitimately skipped or left its pod visibly pending,
/// and, when it was the user's own "Reconcile the containers" gesture, the
/// inventory-unread token too: that gesture is exactly what the token asks
/// for, where a launch can only publish it.
///
/// A machine-boot token that cannot be removed is benign and only logged: a
/// survivor re-schedules idempotent gestures and publishes no error. A
/// surviving inventory-unread token is not, and surfaces: left standing, it
/// would make every later launch publish an error the advertised retry can
/// never clear (review of PR #63).
pub fn settle_machine_tokens(reference_dir: &Path, settled: bool, gesture: bool) -> io::Result<()> {
    if !settled {
        return Ok(());
    }
    if let Err(e) = clear_machine_boot_pending(reference_dir) {
        log::warn!("[Mode] Machine-boot token not cleared: {e}");
    }
    if gesture {
        clear_inventory_unread(reference_dir)?;
    }
    Ok(())
}

/// Host-side token recording that the app booted the Machine (or waited on
/// a boot in flight) and the boot gestures owed to that boot may not have
/// run yet: it is written BEFORE the Machine is driven and consumed only
/// after the startup rollout drove every owed gesture, or by a full
/// Container switch whose explicit start gestures repair everything. A kill
/// between the boot and the gestures, a window spanning the whole image
/// pre-pull, would otherwise leave the next launch a running Machine
/// (machine_booted false), a complete Quadlet listing and current applied
/// markers: no gesture is replanned and an enabled pod that missed its boot
/// stays down for good (issue #67). A launch finding the token treats the
/// Machine as app-booted; a stale token is benign, `start` is a no-op on a
/// running pod and the InvocationID arbitration preserves manual stops.
const MACHINE_BOOT_PENDING: &str = "machine-boot.pending";

pub fn mark_machine_boot_pending(reference_dir: &Path) -> io::Result<()> {
    mark(reference_dir, MACHINE_BOOT_PENDING)
}

/// An indeterminate read is reported as such: the caller treats it as a
/// present token, over-scheduling the benign boot gestures rather than
/// stranding a pod that missed its boot.
pub fn machine_boot_pending(reference_dir: &Path) -> io::Result<bool> {
    reference_dir.join(MACHINE_BOOT_PENDING).try_exists()
}

fn clear_machine_boot_pending(reference_dir: &Path) -> io::Result<()> {
    clear(&reference_dir.join(MACHINE_BOOT_PENDING))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reconciliation_gesture_consumes_both_tokens_only_after_a_success() {
        // The "Reconcile the containers" action replaces the global switch,
        // the only gesture that ever cleared the inventory-unread token: it
        // consumes both durable Machine tokens when the pass settles
        // without a failure, and keeps both after one, a stale token only
        // re-schedules idempotent gestures, where a consumed one would
        // strand a pod the failure left down (issue #67, ADR 0025).
        let dir = tempfile::tempdir().expect("temp dir");
        let reference_dir = dir.path();
        let mark_both = || {
            mark_inventory_unread(reference_dir).unwrap();
            mark_machine_boot_pending(reference_dir).unwrap();
        };

        // A failed pass keeps both.
        mark_both();
        settle_machine_tokens(reference_dir, false, true).unwrap();
        assert!(inventory_unread(reference_dir).unwrap());
        assert!(machine_boot_pending(reference_dir).unwrap());

        // A launch that settled cleanly consumes the boot token alone: the
        // inventory-unread token asks for the user's own gesture.
        settle_machine_tokens(reference_dir, true, false).unwrap();
        assert!(inventory_unread(reference_dir).unwrap());
        assert!(!machine_boot_pending(reference_dir).unwrap());

        // The gesture that settled cleanly consumes both.
        mark_both();
        settle_machine_tokens(reference_dir, true, true).unwrap();
        assert!(!inventory_unread(reference_dir).unwrap());
        assert!(!machine_boot_pending(reference_dir).unwrap());
    }
    #[test]
    fn the_machine_boot_token_can_be_marked_probed_and_cleared() {
        // The token records that the app booted (or waited on) the Machine
        // and the boot gestures owed to that boot may not have run: a kill
        // between the boot and the gestures, the whole image pre-pull,
        // would otherwise strand every enabled pod that missed its boot
        // behind a current applied marker (issue #67). Clearing an absent
        // token is a no-op; marking creates the reference dir if needed.
        let dir = tempfile::tempdir().unwrap();
        let reference_dir = dir.path().join("nested");

        assert!(!machine_boot_pending(&reference_dir).unwrap());
        clear_machine_boot_pending(&reference_dir).unwrap();

        mark_machine_boot_pending(&reference_dir).unwrap();
        assert!(machine_boot_pending(&reference_dir).unwrap());

        clear_machine_boot_pending(&reference_dir).unwrap();
        assert!(!machine_boot_pending(&reference_dir).unwrap());
    }
    #[test]
    fn pending_stops_are_independent_and_clearing_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        mark_stop_pending(root, "alpha").unwrap();
        mark_stop_pending(root, "beta").unwrap();
        assert_eq!(
            std::fs::read(root.join("fadogen-alpha.stop-pending")).unwrap(),
            b"#"
        );
        clear_stop_pending(root, "alpha").unwrap();
        clear_stop_pending(root, "alpha").unwrap();
        assert!(!stop_pending(root, "alpha").unwrap());
        assert!(stop_pending(root, "beta").unwrap());
    }

    #[test]
    fn a_directory_in_place_of_the_inventory_marker_prevents_settlement() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("inventory-unread.marker")).unwrap();
        assert!(settle_machine_tokens(dir.path(), true, true).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_loop_is_not_an_absent_machine_boot_marker() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("machine-boot.pending");
        std::os::unix::fs::symlink(&marker, &marker).unwrap();
        assert!(machine_boot_pending(dir.path()).is_err());
    }
}
