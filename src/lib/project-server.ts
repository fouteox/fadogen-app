import { DEV_MODE, type Project } from "@/types";

/** Whether the project runs as processes of its own, which the app supervises. */
export function hasProjectProcesses({ mode, server }: Pick<Project, "mode" | "server">) {
  return mode === DEV_MODE.NATIVE && (server === "laravel-go" || server === "laravel-rust");
}

/** Whether PHP answers for the project, as the Proxy local renders it. */
export function isServedByPhp(project: Pick<Project, "mode" | "server" | "manual_port">) {
  const onHandSetPort = project.mode === DEV_MODE.NATIVE && project.manual_port !== null;
  return (project.server === "php" || project.server === "custom") && !onHandSetPort;
}
