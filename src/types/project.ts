export type ProjectFramework =
  | "laravel"
  | "symfony"
  | "react"
  | "vue"
  | "next"
  | "nuxt"
  | "svelte"
  | "sveltekit";

export type ProjectSource = "standalone" | "watched";

export interface Project {
  id: string;
  name: string;
  path: string;
  framework: ProjectFramework | null;
  source?: ProjectSource;
  isSharing?: boolean;
  isDeployed?: boolean;
  gitRemoteURL?: string | null;
}

export interface DeployedProject {
  id: string;
  name: string;
  deploymentStatus: "deployed" | "deploying" | "failed" | "pending";
  gitRemoteURL?: string | null;
}
