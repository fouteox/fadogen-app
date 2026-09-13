import type { TFunction } from "i18next";
import type { MachineState, PodmanStatus } from "@/types";

/**
 * Human-readable reason why the Container mode is unavailable, or null when
 * the Engine makes it available.
 */
export function containerModeUnavailableReason(t: TFunction, podman: PodmanStatus): string | null {
  switch (podman.unavailableReason) {
    case null:
      return null;
    case "platformUnsupported":
      return t("Container mode is only available on macOS with Apple silicon");
    case "podmanNotInstalled":
      return t("Podman is not installed");
    case "podmanTooOld":
      return t("Podman {{version}} is too old, {{minimum}} or later is required", {
        version: podman.version ?? "",
        minimum: podman.minimumVersion,
      });
    case "probeFailed":
      return t("Podman could not be probed: {{detail}}", { detail: podman.probeError ?? "" });
  }
}

/**
 * What the developer can do about an unavailable Container mode. Fadogen never
 * installs Podman nor elevates privileges: it only points the way.
 */
export function containerModeNextStep(t: TFunction, podman: PodmanStatus): string | null {
  switch (podman.unavailableReason) {
    case null:
      return null;
    case "platformUnsupported":
      return t("Only the native mode is available on this machine.");
    case "podmanNotInstalled":
      return t(
        "Install Podman {{minimum}} or later yourself (brew install podman, or the installer from podman.io), then come back here.",
        { minimum: podman.minimumVersion },
      );
    case "podmanTooOld":
      return t(
        "Update Podman to {{minimum}} or later yourself (brew upgrade podman, or the installer from podman.io), then come back here.",
        { minimum: podman.minimumVersion },
      );
    case "probeFailed":
      return t("Check that `podman --version` works in a terminal, then come back here.");
  }
}

/**
 * Machine states that describe a reconciliation in progress, as opposed to
 * the steady states (`absent`, `stopped`, `running`) that hold on their own.
 */
export function isTransientMachineState(state: MachineState): boolean {
  return state === "creating" || state === "starting";
}

/**
 * Human-readable label for the state of the default Machine, or null when it
 * could not be observed (Engine unavailable).
 */
export function machineStateLabel(t: TFunction, machine: MachineState | null): string | null {
  switch (machine) {
    case null:
      return null;
    case "absent":
      return t("Machine absent");
    case "creating":
      return t("Machine being created…");
    case "stopped":
      return t("Machine stopped");
    case "starting":
      return t("Machine starting…");
    case "running":
      return t("Machine running");
  }
}
