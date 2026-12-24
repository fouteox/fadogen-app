import type { TFunction } from "i18next";
import {
  DEV_MODE,
  type DevMode,
  type HostWarning,
  type MachineState,
  type ModeStatus,
  type PodmanStatus,
} from "@/types";

/**
 * Human-readable reason why the Container mode is unavailable, or null when
 * the Engine makes it available.
 */
export function containerModeUnavailableReason(t: TFunction, podman: PodmanStatus): string | null {
  switch (podman.unavailableReason) {
    case null:
      return null;
    case "platformUnsupported":
      return t(
        "Container mode is only available on Linux, on Windows x64 and on macOS with Apple silicon",
      );
    case "wslUnavailable":
      return t("WSL 2 is not available on this computer");
    case "podmanNotInstalled":
      return t("Podman is not installed");
    case "podmanTooOld":
      return t("Podman {{version}} is too old, {{minimum}} or later is required", {
        version: podman.version ?? "",
        minimum: podman.minimumVersion,
      });
    case "userSystemdUnavailable":
      return t("The systemd of your session does not answer: {{detail}}", {
        detail: podman.probeError ?? "",
      });
    case "quadletGeneratorMissing":
      return t("systemd does not find the Quadlet generator of Podman");
    case "wslProbeFailed":
      return t("WSL could not be probed: {{detail}}", { detail: podman.probeError ?? "" });
    case "probeFailed":
      return t("Podman could not be probed: {{detail}}", { detail: podman.probeError ?? "" });
  }
}

/**
 * What the developer can do about an unavailable Container mode. Fadogen never
 * installs Podman or WSL nor elevates privileges: it only points the way, to
 * Homebrew on a host that has a Machine and to the distribution's package
 * manager on a host that runs the Engine itself.
 */
export function containerModeNextStep(
  t: TFunction,
  podman: PodmanStatus,
  host: Pick<ModeStatus, "hasMachine">,
): string | null {
  const values = { minimum: podman.minimumVersion };
  switch (podman.unavailableReason) {
    case null:
      return null;
    case "platformUnsupported":
      return t("Only the native mode is available on this machine.");
    case "wslUnavailable":
      return t(
        "Fadogen never installs WSL, which asks for administrator rights. Run this command yourself in an administrator terminal, restart Windows if it asks for it, then come back here:",
      );
    case "podmanNotInstalled":
      return host.hasMachine
        ? t(
            "Install Podman {{minimum}} or later yourself, with the installer from podman.io, Homebrew on macOS or winget on Windows, then come back here.",
            values,
          )
        : t(
            "Install Podman {{minimum}} or later yourself with the package manager of your distribution, then come back here.",
            values,
          );
    case "podmanTooOld":
      return host.hasMachine
        ? t(
            "Update Podman to {{minimum}} or later yourself, with the installer from podman.io, Homebrew on macOS or winget on Windows, then come back here.",
            values,
          )
        : t(
            "Update Podman to {{minimum}} or later yourself with the package manager of your distribution, then come back here.",
            values,
          );
    case "userSystemdUnavailable":
      return t(
        "The systemd of your session starts the pods. Check that `systemctl --user show --property=Version` works in a terminal, then come back here.",
      );
    case "quadletGeneratorMissing":
      return t(
        "systemd starts the pods through this generator, which a Podman installed by Homebrew or by hand leaves where systemd does not look. Install Podman {{minimum}} or later yourself with the package manager of your distribution, then come back here.",
        values,
      );
    case "wslProbeFailed":
      return t("Check that `wsl --status` works in a terminal, then come back here.");
    case "probeFailed":
      return t("Check that `podman --version` works in a terminal, then come back here.");
  }
}

/**
 * The command that lifts the blocker, for the developer to run, null when
 * the blocker has none: only a missing WSL comes with one.
 */
export function containerModeCommand(podman: PodmanStatus): string | null {
  return podman.unavailableReason === "wslUnavailable" ? podman.wslCommand : null;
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

/**
 * The Machine state the dashboard shows, null when it shows none: before the
 * first status lands, while the Machine could not be observed, and on a host
 * that has no Machine at all, where the Engine runs on the host itself.
 * Elsewhere a creation or a start in progress, event-driven, wins over the
 * polled state, which can lag behind for minutes during an init.
 */
export function shownMachineState(
  status: Pick<ModeStatus, "hasMachine" | "machine"> | null,
  phase: MachineState | null,
): MachineState | null {
  if (!status?.hasMachine) return null;
  return phase ?? status.machine;
}

/** What the dashboard shows of one host warning. */
export interface HostWarningNotice {
  message: string;
  /**
   * The lines the developer puts in a file of theirs to lift the warning,
   * shown before the command that applies them, null when the warning asks
   * for none.
   */
  setting: string | null;
  /** The command the developer runs to lift the warning, null when none does. */
  command: string | null;
  /** What the host itself said, null when it said nothing. */
  detail: string | null;
}

/** One notice per host warning the mode status carries. */
export function hostWarningNotice(t: TFunction, warning: HostWarning): HostWarningNotice {
  switch (warning.kind) {
    case "lingerDisabled":
      return {
        message: t(
          "Fadogen could not make sure lingering is on for your user: without it, your pods stop when you log out and only come back when you log in again. Turn it on yourself:",
        ),
        setting: null,
        command: warning.command,
        detail: warning.stderr === "" ? null : warning.stderr,
      };
    case "networkOnlineInactive":
      return {
        message: t(
          "network-online.target is {{state}} on this host: every pod waits for it and starts 90 seconds late, because nothing pulls it in at boot. Pull it in as root:",
          { state: warning.state },
        ),
        setting: null,
        command: warning.command,
        detail: null,
      };
    case "userModeNetworkingOff":
      return {
        message: t(
          "The default Podman Machine runs without user-mode networking: no pod can reach the services Fadogen runs on this computer. Fadogen never changes a Machine that holds your own containers. Turn the mode on yourself, knowing that the first command stops every container of the Machine:",
        ),
        setting: null,
        command: warning.command,
        detail: null,
      };
    case "drivesOver9p":
      return {
        message: t(
          "Your Windows drives reach the Podman Machine over 9p, the default of WSL: every page and every PHP command of a project in a pod runs several times slower than over virtiofs. Fadogen never changes this setting of WSL, which Microsoft calls experimental and which holds for all your distributions. To serve the drives over virtiofs, put these lines in {{file}}, under its [wsl2] section if it already has one, then run the commands below, knowing that the first one stops every WSL distribution of yours:",
          { file: warning.file },
        ),
        setting: warning.setting,
        command: warning.command,
        detail: null,
      };
  }
}

/**
 * Whether the notice of a first switch also announces the linger: only on
 * the way into the Container mode, on a host that runs the Engine itself, where the app turns on that setting of
 * the user, which outlives Fadogen.
 */
export function announcesLinger(
  status: Pick<ModeStatus, "hasMachine"> | null,
  target: DevMode,
  showDataNotice: boolean,
): boolean {
  return status !== null && !status.hasMachine && target === DEV_MODE.CONTAINER && showDataNotice;
}
