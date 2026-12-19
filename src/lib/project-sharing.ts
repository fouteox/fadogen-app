import type { TunnelState } from "@/bindings";
import type { Project } from "@/types";
import { hasProjectProcesses, isServedByPhp } from "./project-server";

export function projectOptions(project: Project) {
  return {
    native: project.mode === "native",
    php: isServedByPhp(project),
    compiled: hasProjectProcesses(project),
    rust: project.server === "laravel-rust",
  };
}

// A live tunnel must remain stoppable even while the local server is down.
export function sharingControls(
  mode: Project["mode"],
  tunnel: TunnelState,
  ready: boolean,
  updating: boolean,
) {
  const pending = tunnel.status === "starting" || tunnel.status === "stopping";
  const running = tunnel.status === "running";
  const container = mode === "container";
  const canStart = ready && !container && !pending && !running && !updating;
  const canInvite = running && ready && !updating;
  return { pending, running, container, canStart, canInvite };
}
