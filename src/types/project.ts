// Re-export Project from the main types (backend model)
export type { Project } from "./index";

export interface DeployedProject {
  id: string;
  name: string;
  deploymentStatus: "deployed" | "deploying" | "failed" | "pending";
  gitRemoteURL?: string | null;
}
