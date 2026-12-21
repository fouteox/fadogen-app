import { expect, test } from "bun:test";
import type { SiteDeployment } from "@/types";
import {
  availableSiteServers,
  deploymentSitesForServer,
  previewsOf,
  productionState,
  projectSites,
  selectedSite,
  siteServerLabel,
  siteDefaults,
  siteErrors,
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
    previousTunnelId: null,
    previousTunnelToken: null,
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
    dns01: null,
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
  expect(siteErrors(existing, server.id, [pending])).toEqual({
    domain: "taken",
    id: "taken",
    bluePort: "taken",
    greenPort: "taken",
  });
  expect(siteErrors({ ...fresh, bluePort: existing.greenPort }, server.id, [pending])).toEqual({
    bluePort: "taken",
  });
  expect(siteErrors({ ...fresh, greenPort: existing.bluePort }, server.id, [pending])).toEqual({
    greenPort: "taken",
  });
  expect(siteErrors({ ...fresh, greenPort: fresh.bluePort }, server.id, [])).toEqual({
    bluePort: "duplicate",
    greenPort: "duplicate",
  });
  expect(siteErrors(existing, "another", [pending])).toEqual({});
  expect(siteErrors(existing, server.id, [{ ...linked, removed: true }])).toEqual({});
});

test("site input respects the server limits before linking", () => {
  const check = (values: Partial<typeof linked.configuration>) =>
    siteErrors({ ...linked.configuration, ...values }, server.id, []);
  for (const domain of [
    "localhost",
    "a..com",
    "-a.example",
    "a-.example",
    "https://demo.com",
    "x".repeat(64) + ".com",
    "a.".repeat(127) + "com",
  ])
    expect(check({ domain }).domain).toBe("invalid");
  for (const id of ["", "A", "test site", "a".repeat(49)]) expect(check({ id }).id).toBe("invalid");
  for (const repository of ["ghcr.io/a", "ghcr.io/a/b/c", "ghcr.io/a/b:tag", "docker.io/a/b"])
    expect(check({ repository }).repository).toBe("invalid");
  for (const healthPath of ["", "//ready", "ready", "/api?q", "/" + "a".repeat(1024)])
    expect(check({ healthPath }).healthPath).toBe("invalid");
  for (const greenPort of [1023, 10080, 65536, 2000.5])
    expect(check({ greenPort }).greenPort).toBe("invalid");
  for (const containerPort of [0, 65536, 1.5])
    expect(check({ containerPort }).containerPort).toBe("invalid");
  expect(
    check({
      containerPort: 1,
      bluePort: 1024,
      greenPort: 65535,
      domain: "a".repeat(63) + ".com",
      healthPath: "/A_b/~.-",
      id: "a".repeat(48),
    }),
  ).toEqual({});
});

test("a preview range conflicts on any port another site holds, and a range holds them all", () => {
  const fresh = {
    ...linked.configuration,
    domain: "preview.example.com",
    id: "previews",
    bluePort: 18070,
    greenPort: 18089,
  };
  const check = (site: typeof fresh, sites = [linked]) =>
    siteErrors(site, server.id, sites, "preview");
  expect(check(fresh)).toEqual({ bluePort: "taken" });
  expect(check({ ...fresh, greenPort: 18080 })).toEqual({ greenPort: "taken" });
  expect(check({ ...fresh, bluePort: 19000, greenPort: 19019 })).toEqual({});
  // Two to a hundred ports, without the tunnel's HTTP port.
  expect(check({ ...fresh, greenPort: fresh.bluePort }, [])).toEqual({ greenPort: "invalid" });
  expect(check({ ...fresh, bluePort: 19000, greenPort: 19100 }, [])).toEqual({
    greenPort: "invalid",
  });
  expect(check({ ...fresh, bluePort: 10070, greenPort: 10089 }, [])).toEqual({
    greenPort: "invalid",
  });
  // The longest preview name, pr-999999.<domain>, stays a valid domain.
  const long = "a".repeat(60) + "." + "b".repeat(60) + "." + "c".repeat(60) + "." + "d".repeat(63);
  expect(
    siteErrors({ ...fresh, domain: long, bluePort: 19000, greenPort: 19019 }, server.id, []),
  ).toEqual({});
  expect(check({ ...fresh, domain: long, bluePort: 19000, greenPort: 19019 }, [])).toEqual({
    domain: "invalid",
  });
  const environment = {
    ...linked,
    id: "env",
    environment: "preview" as const,
    configuration: fresh,
  };
  const production = { ...linked.configuration, id: "fresh", domain: "fresh.example.com" };
  expect(
    siteErrors({ ...production, bluePort: 18075, greenPort: 18200 }, server.id, [environment]),
  ).toEqual({ bluePort: "taken" });
});

test("only an implicit target can open the first site", () => {
  const second = { ...linked, id: "another" };
  expect(selectedSite([linked, second])).toBe(linked);
  expect(selectedSite([linked, second], second.id)).toBe(second);
  expect(selectedSite([linked], second.id)).toBeUndefined();
  expect(selectedSite([], linked.id)).toBeUndefined();
  expect(selectedSite([linked], "")).toBeUndefined();
  expect(siteServerLabel(server)).toBe("srv · 203.0.113.1");
});
