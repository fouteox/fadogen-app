import { describe, expect, test } from "bun:test";
import type { DeploymentSite, SiteDeployment } from "@/bindings";
import { deploymentSitesForServer, previewsOf } from "@/lib/deployment-sites";

const observed = (id: string, domain: string): SiteDeployment => ({
  id,
  domain,
  active: "blue",
  image: "ghcr.io/acme/app:" + "a".repeat(40),
  previousImage: null,
});

const site = (id: string, environment: DeploymentSite["environment"]): DeploymentSite => ({
  id,
  serverId: "server",
  environment,
  projectName: "app",
  configuration: {
    id: "app",
    projectId: "project",
    domain: "preview.example.com",
    repository: "ghcr.io/acme/app",
    containerPort: 8080,
    bluePort: 19000,
    greenPort: 19009,
    healthPath: "/ready",
  },
  removalRequested: false,
  removed: false,
  createdAt: "2026-12-17T00:00:00Z",
});

describe("previewsOf", () => {
  test("keeps the previews of this environment only, by pull request", () => {
    const runtime = [
      observed("env-pr-12", "pr-12.preview.example.com"),
      observed("env-pr-3", "pr-3.preview.example.com"),
      observed("env-pr-0", "pr-0.preview.example.com"),
      observed("env-pr-3x", "pr-3x.preview.example.com"),
      observed("other-pr-1", "pr-1.other.example.com"),
      observed("env", "preview.example.com"),
    ];
    expect(previewsOf("env", runtime).map((preview) => preview.number)).toEqual([3, 12]);
  });
});

describe("deploymentSitesForServer", () => {
  test("a preview environment lists its previews and a production site none", () => {
    const runtime = [observed("env-pr-7", "pr-7.preview.example.com"), observed("prod-pr-1", "x")];
    const rows = deploymentSitesForServer(
      "server",
      [site("env", "preview"), site("prod", "production")],
      runtime,
    );
    expect(rows.map((row) => row.previews.map((preview) => preview.domain))).toEqual([
      ["pr-7.preview.example.com"],
      [],
    ]);
  });
});
