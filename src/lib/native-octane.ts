import type { UnitTone } from "@/lib/units";
import { DEV_MODE, type DevMode, type NativeOctaneState } from "@/types";

/** How often a project page reads a server that is still coming up. */
export const NATIVE_OCTANE_STARTING_INTERVAL = 1_000;

/**
 * How often a project page reads a server it watches. No event fires when a
 * native Octane server exits, only the poll shows it while the page is open.
 */
export const NATIVE_OCTANE_WATCH_INTERVAL = 5_000;

/** Whether the project page shows the native Octane server of a project in `mode`. */
export function showsNativeOctane(mode: DevMode): boolean {
  return mode === DEV_MODE.NATIVE;
}

/**
 * The poll of a project's native Octane server: fast while it starts, slow
 * while there is a server to watch, none where no server can run.
 */
export function nativeOctanePollInterval(state: NativeOctaneState | undefined): number | false {
  switch (state?.state) {
    case "starting":
      return NATIVE_OCTANE_STARTING_INTERVAL;
    case "running":
    case "stopped":
    case "exited":
      return NATIVE_OCTANE_WATCH_INTERVAL;
    default:
      return false;
  }
}

/** What the Octane toggle says it does, by the project's mode and platform. */
export type OctaneDescription = "pod" | "native" | "nativeUnsupported";

export function octaneDescription(
  mode: DevMode,
  state: NativeOctaneState | undefined,
): OctaneDescription {
  if (mode === DEV_MODE.CONTAINER) return "pod";
  return state?.state === "unsupported" ? "nativeUnsupported" : "native";
}

/** The row a project page shows for its native Octane server. */
export type NativeOctaneRow = {
  tone: UnitTone;
  /** Whether the page offers to start the server again, and how it reads. */
  action: "restart" | "start" | null;
} & (
  | { status: "running"; port: number }
  | { status: "starting" }
  | { status: "stopped" }
  | { status: "exited"; exitStatus: string; output: string[] }
);

/**
 * The server row, or nothing when no native server is wanted: Octane off,
 * the project in its pod, or a platform with no native Octane. The mode and
 * the flag decide before the state does, a state read before a switch
 * staying in the cache after it. A server the project wants and does not
 * run is a failure, as a Unit whose desired state is active and that is not.
 */
export function nativeOctaneRow(
  mode: DevMode,
  octane: boolean,
  state: NativeOctaneState | undefined,
): NativeOctaneRow | null {
  if (!octane || !showsNativeOctane(mode)) return null;
  switch (state?.state) {
    case "running":
      return { tone: "active", action: "restart", status: "running", port: state.port };
    case "starting":
      return { tone: "inactive", action: null, status: "starting" };
    case "stopped":
      return { tone: "failed", action: "start", status: "stopped" };
    case "exited":
      return {
        tone: "failed",
        action: "start",
        status: "exited",
        exitStatus: state.status,
        output: state.output,
      };
    default:
      return null;
  }
}
