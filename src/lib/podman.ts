import type { TFunction } from "i18next";
import type { PodmanStatus } from "@/types";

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
 * What the developer can do about an unavailable Container mode. Spin never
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
