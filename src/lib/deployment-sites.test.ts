import { expect, test } from "bun:test";
import {
  availableSiteServers,
  deploymentSitesForServer,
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
    { site: pending, removing: true, observed: undefined },
  ]);
  expect(projectSites(project.id, [pending, removed, other, unrelated])).toEqual([pending, other]);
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

test("only an implicit target can open the first site", () => {
  const second = { ...linked, id: "another" };
  expect(selectedSite([linked, second])).toBe(linked);
  expect(selectedSite([linked, second], second.id)).toBe(second);
  expect(selectedSite([linked], second.id)).toBeUndefined();
  expect(selectedSite([], linked.id)).toBeUndefined();
  expect(selectedSite([linked], "")).toBeUndefined();
  expect(siteServerLabel(server)).toBe("srv · 203.0.113.1");
});
