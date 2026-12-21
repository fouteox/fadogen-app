import type { DeploymentSite, SiteDeployment } from "@/types";
import type { ProductionWorkflow, WorkflowRun } from "@/lib/production-workflow";
import { project } from "./project";
import { server } from "./server";

export const linked: DeploymentSite = {
  id: "site",
  serverId: server.id,
  environment: "production",
  projectName: project.name,
  configuration: {
    id: "my-app",
    projectId: project.id,
    domain: "app.example.com",
    repository: "ghcr.io/acme/app",
    containerPort: 8080,
    bluePort: 18080,
    greenPort: 18081,
    healthPath: "/ready",
    dns01: { provider: "cloudflare", zone: "example.com", acmeEmail: "ops@example.com" },
    tunneled: false,
  },
  removalRequested: false,
  removed: false,
  createdAt: "2026-09-27T00:00:00Z",
};

export const deployed: SiteDeployment = {
  id: linked.id,
  domain: linked.configuration.domain,
  active: "blue",
  image: "ghcr.io/acme/app:" + "b".repeat(40),
  previousImage: "ghcr.io/acme/app:" + "a".repeat(40),
};

export function workflowFixture(status: WorkflowRun["status"] = "running"): ProductionWorkflow {
  const run: WorkflowRun = {
    id: 3,
    commit: "e6c1f90",
    title: "Round totals to the nearest cent",
    author: "Camille",
    startedAt: "2026-12-15T10:00:00Z",
    status,
    durationSeconds: 78,
    jobs: [
      {
        name: "Build image",
        steps: [
          { name: "Checkout", status: "succeeded", durationSeconds: 3 },
          { name: "Set up Buildx", status: "succeeded", durationSeconds: 7 },
          { name: "Build and publish", status },
        ],
      },
      {
        name: "Deploy to production",
        steps: [
          {
            name: "Deploy through the site key",
            status: status === "succeeded" ? "succeeded" : "waiting",
          },
        ],
      },
    ],
  };
  return {
    siteId: linked.id,
    repository: "acme/app",
    branch: "main",
    automatic: true,
    activeDigest: "sha256:" + "b".repeat(64),
    canCancel: true,
    canRetry: true,
    dispatch: async () => {},
    runs: [
      run,
      {
        ...run,
        id: 2,
        title: "Export orders",
        commit: "bbbbbbb",
        status: "succeeded",
        digest: "sha256:" + "b".repeat(64),
        jobs: [],
      },
      {
        ...run,
        id: 1,
        title: "Add orders page",
        commit: "aaaaaaa",
        status: "succeeded",
        digest: "sha256:" + "a".repeat(64),
        jobs: [],
      },
    ],
  };
}
