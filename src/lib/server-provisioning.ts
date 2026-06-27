import { SERVER_STATUS, type ServerStatus } from "@/types";

/**
 * The UI-facing lifecycle phase of a server, derived from its persisted status
 * plus the local run signals. Drives which view the dedicated page renders:
 *
 * - `waiting-for-ip` — a cloud server whose provider has not assigned an IP yet.
 * - `provisioning`   — a run is in flight (or about to auto-start). Shows live
 *                      progress + logs.
 * - `failed`         — provisioning ended without completing. Offers a retry.
 * - `provisioned`    — fully provisioned and healthy. Shows the server overview.
 */
export type ServerPhase = "waiting-for-ip" | "provisioning" | "failed" | "provisioned";

/**
 * Why a server is in the `failed` phase, so the view can show an accurate
 * message without re-deriving the cause:
 *
 * - `interrupted` — an orphaned run left by an app quit/crash mid-provisioning.
 * - `error`       — a provision mutation errored this session (carries detail).
 * - `generic`     — a persisted `failed` status with no in-session error.
 */
export type ProvisioningFailure = "interrupted" | "error" | "generic";

/** The inputs the provisioning phase is derived from. */
export interface ProvisioningSignals {
  status: ServerStatus;
  /** The server has a managed user, i.e. provisioning has completed. */
  isProvisioned: boolean;
  /** This client kicked off the run (gates orphan detection across remounts). */
  startedHere: boolean;
  /** Buffered log lines exist for this server. */
  hasLogs: boolean;
  /** A provision mutation is currently in flight. */
  isMutating: boolean;
  /** The last provision mutation errored in this session. */
  hasMutationError: boolean;
}

/**
 * A `provisioning` status with no live run on this client (nothing started
 * here, no pending mutation, no buffered logs) is an orphan left by an app
 * quit/crash mid-run: the backend's run map is empty, so it can neither be
 * cancelled nor resumed — only restarted. Note an orphan implies the run was
 * never started here, so it can never coincide with an in-session mutation error.
 */
function isOrphanedRun(s: ProvisioningSignals): boolean {
  return s.status === SERVER_STATUS.PROVISIONING && !s.startedHere && !s.isMutating && !s.hasLogs;
}

/**
 * Whether a real provisioning run is currently in flight, i.e. cancellable. A
 * `provisioning` status backed by a live run on this client, or a pending
 * mutation (covers the gap before the status flips). Excludes orphans.
 *
 * A mutation error means this client's run is over (failed), so it is never
 * active — even in the transient window where the status still reads
 * `provisioning` before the backend's `failed` broadcast lands. Without this,
 * a failed run would briefly show a useless Cancel button instead of Retry.
 */
export function isRunActive(s: ProvisioningSignals): boolean {
  if (s.hasMutationError) return false;
  return (s.status === SERVER_STATUS.PROVISIONING && !isOrphanedRun(s)) || s.isMutating;
}

/** Maps the run signals to the single UI phase the page should render. */
export function deriveServerPhase(s: ProvisioningSignals): ServerPhase {
  if (isRunActive(s)) return "provisioning";
  if (s.status === SERVER_STATUS.WAITING_FOR_IP) return "waiting-for-ip";
  if (s.isProvisioned) return "provisioned";
  if (s.status === SERVER_STATUS.FAILED || isOrphanedRun(s) || s.hasMutationError) {
    return "failed";
  }
  // `created`/`ready` but not provisioned and no run yet: an admin's auto-start
  // is imminent, or a member is waiting for an admin to provision. Group both
  // under `provisioning` rather than `failed`; the view shows live progress only
  // for an actually-active run (see `isRunActive`), so a member sees the neutral
  // "not provisioned" summary, not a misleading spinner.
  return "provisioning";
}

/** The failure cause when the server is in the `failed` phase, else `null`. */
export function deriveFailure(s: ProvisioningSignals): ProvisioningFailure | null {
  if (deriveServerPhase(s) !== "failed") return null;
  if (s.hasMutationError) return "error";
  if (isOrphanedRun(s)) return "interrupted";
  return "generic";
}
