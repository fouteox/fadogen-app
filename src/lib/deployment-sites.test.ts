import { expect, test } from "bun:test";
import type { SiteDeployment } from "@/bindings";
import {
  availableSiteServers,
  deploymentSitesForServer,
  previewsOf,
  productionState,
  projectSites,
  siteDefaults,
  siteConflict,
} from "./deployment-sites";
import { deployed, linked } from "@/test/production";
import { project } from "@/test/project";
import { server } from "@/test/server";

test("pending removals stay visible, removed and unrelated sites do not", () => {
  const pending = { ...linked, removalRequested: true };
  const removed = { ...linked, id: "removed", removed: true };
  const other = { ...linked, id: "other", serverId: "another-server" };
  const unrelated = {
    ...linked,
    configuration: { ...linked.configuration, projectId: "unrelated" },
  };
  expect(deploymentSitesForServer(server.id, [pending, removed, other])).toEqual([
    { site: pending, removing: true, observed: undefined, previews: [] },
  ]);
  const preview = { ...linked, id: "preview", environment: "preview" as const };
  expect(projectSites(project.id, [pending, removed, other, unrelated, preview])).toEqual([
    pending,
    other,
    preview,
  ]);
});

test("site suggestions avoid collisions on the same host only", () => {
  expect(siteDefaults("My App", server.id, [linked])).toEqual({
    id: "my-app-2",
    bluePort: 18082,
    greenPort: 18083,
  });
  expect(siteDefaults("My App", "other", [linked])).toEqual({
    id: "my-app",
    bluePort: 18080,
    greenPort: 18081,
  });
  expect(siteDefaults("___", server.id, []).id).toBe("site");
  expect(siteDefaults("x".repeat(90), server.id, []).id.length).toBe(48);
});

test("SSH failures never turn stale data into a deployment claim", () => {
  expect(productionState(true, "error", deployed)).toBe("removing");
  expect(productionState(false, "error", deployed)).toBe("error");
  expect(productionState(false, "pending")).toBe("pending");
  expect(productionState(false, "success")).toBe("linked");
  expect(productionState(false, "success", { ...deployed, image: "", active: "pending" })).toBe(
    "linked",
  );
  expect(productionState(false, "success", deployed)).toBe("deployed");
});

test("linking only offers a ready deploy user and a configured tunnel", () => {
  const tunnel = {
    integrationId: "int",
    zoneId: "zone",
    zoneName: "example.org",
    sshSubdomain: "ssh",
    tunnelId: "tid",
    tunnelToken: null,
    dnsRecordId: null,
  };
  const tunneled = { ...server, tunnel };
  expect(
    availableSiteServers([
      server,
      { ...server, managedUsername: null },
      { ...server, managedUsername: "root" },
      { ...server, status: "provisioning" },
      { ...server, tunnel: { ...tunnel, tunnelId: null } },
      tunneled,
    ]),
  ).toEqual([server, tunneled]);
});

const observed = (id: string, domain: string): SiteDeployment => ({
  id,
  domain,
  active: "blue",
  image: "ghcr.io/acme/app:" + "a".repeat(40),
  previousImage: null,
});

const previewEnvironment = {
  ...linked,
  id: "env",
  environment: "preview" as const,
  configuration: {
    ...linked.configuration,
    id: "previews",
    domain: "preview.example.com",
    bluePort: 18080,
    greenPort: 18099,
    dns01: undefined,
  },
};

test("previews of an environment only, ordered by pull request", () => {
  const runtime = [
    observed("env-pr-12", "pr-12.preview.example.com"),
    observed("env-pr-3", "pr-3.preview.example.com"),
    observed("env-pr-0", "pr-0.preview.example.com"),
    observed("env-pr-3x", "pr-3x.preview.example.com"),
    observed("other-pr-1", "pr-1.other.example.com"),
    observed("env", "preview.example.com"),
  ];
  expect(previewsOf("env", runtime).map((preview) => preview.number)).toEqual([3, 12]);
  const rows = deploymentSitesForServer(
    server.id,
    [previewEnvironment, { ...linked, id: "prod" }],
    [observed("env-pr-7", "pr-7.preview.example.com"), observed("prod-pr-1", "x")],
  );
  expect(rows.map((row) => row.previews.map((preview) => preview.domain))).toEqual([
    ["pr-7.preview.example.com"],
    [],
  ]);
});

test("a preview environment is proposed a name of its own and a free range of 20 ports", () => {
  expect(siteDefaults("My App", server.id, [], "preview")).toEqual({
    id: "my-app-previews",
    bluePort: 19000,
    greenPort: 19019,
  });
  const taken = {
    ...previewEnvironment,
    configuration: { ...previewEnvironment.configuration, bluePort: 19000, greenPort: 19019 },
  };
  expect(siteDefaults("My App", server.id, [taken], "preview")).toEqual({
    id: "my-app-previews",
    bluePort: 19020,
    greenPort: 19039,
  });
  expect(siteDefaults("x".repeat(90), server.id, [], "preview").id.length).toBe(48);
});

test("site suggestions step over every port of a preview range", () => {
  expect(siteDefaults("My App", server.id, [previewEnvironment])).toEqual({
    id: "my-app",
    bluePort: 18100,
    greenPort: 18101,
  });
});

test("site conflicts include pending removals and check both host ports across roles", () => {
  const pending = { ...linked, removalRequested: true };
  const existing = linked.configuration;
  const fresh = {
    ...existing,
    domain: "fresh.example.com",
    id: "fresh",
    bluePort: 19000,
    greenPort: 19001,
  };
  expect(siteConflict(existing, server.id, [pending])).toBe("domain");
  expect(siteConflict({ ...fresh, id: existing.id }, server.id, [pending])).toBe("id");
  expect(siteConflict({ ...fresh, bluePort: existing.greenPort }, server.id, [pending])).toBe(
    "bluePort",
  );
  expect(siteConflict({ ...fresh, greenPort: existing.bluePort }, server.id, [pending])).toBe(
    "greenPort",
  );
  expect(siteConflict({ ...fresh, greenPort: fresh.bluePort }, server.id, [])).toBe("greenPort");
  expect(siteConflict(existing, "another", [pending])).toBeUndefined();
  expect(siteConflict(existing, server.id, [{ ...linked, removed: true }])).toBeUndefined();
});

test("a preview range conflicts on any port another site holds, and a range holds them all", () => {
  const fresh = {
    ...linked.configuration,
    domain: "preview.example.com",
    id: "previews",
    bluePort: 18070,
    greenPort: 18089,
  };
  expect(siteConflict(fresh, server.id, [linked], "preview")).toBe("bluePort");
  expect(siteConflict({ ...fresh, greenPort: 18080 }, server.id, [linked], "preview")).toBe(
    "greenPort",
  );
  expect(siteConflict({ ...fresh, greenPort: fresh.bluePort }, server.id, [], "preview")).toBe(
    "greenPort",
  );
  expect(
    siteConflict({ ...fresh, bluePort: 19000, greenPort: 19019 }, server.id, [linked], "preview"),
  ).toBeUndefined();
  const environment = {
    ...linked,
    id: "env",
    environment: "preview" as const,
    configuration: fresh,
  };
  const production = { ...linked.configuration, id: "fresh", domain: "fresh.example.com" };
  expect(
    siteConflict({ ...production, bluePort: 18075, greenPort: 18200 }, server.id, [environment]),
  ).toBe("bluePort");
});
