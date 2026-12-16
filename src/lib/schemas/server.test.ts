import { describe, expect, test } from "bun:test";
import {
  customServerSchema,
  providerServerSchema,
  tunnelDefaultValues,
  tunnelFromValues,
  tunnelSchema,
  type TunnelFieldValues,
} from "./server";

function values(over: Partial<TunnelFieldValues>): TunnelFieldValues {
  return {
    enabled: true,
    cfIntegrationId: "cf-1",
    zoneId: "zone-1",
    zoneName: "example.com",
    sshSubdomain: "ssh",
    ...over,
  };
}

describe("server tunnels", () => {
  test("a complete tunnel maps the zone and trims the SSH subdomain", () => {
    const tunnel = values({ sshSubdomain: " login " });
    expect(tunnelSchema.safeParse(tunnel).success).toBe(true);
    expect(tunnelFromValues(tunnel)).toEqual({
      integrationId: "cf-1",
      zoneId: "zone-1",
      zoneName: "example.com",
      sshSubdomain: "login",
    });
  });
  test("disabling a previously completed tunnel drops its configuration", () => {
    const tunnel = values({ enabled: false });
    expect(tunnelSchema.safeParse(tunnel).success).toBe(true);
    expect(tunnelFromValues(tunnel)).toBeNull();
  });
  for (const field of ["cfIntegrationId", "zoneId", "zoneName", "sshSubdomain"]) {
    test(`an enabled tunnel needs a nonblank ${field}`, () => {
      for (const missing of ["", "  "]) {
        const tunnel = values({ [field]: missing });
        expect(tunnelSchema.safeParse(tunnel).success).toBe(false);
        expect(tunnelFromValues(tunnel)).toBeNull();
      }
    });
  }
});
const custom = {
  name: "web",
  ip: "203.0.113.1",
  username: "root",
  port: "22",
  authMethod: "password",
  agentKey: "",
  password: "secret",
  sudoPassword: "",
  tunnel: tunnelDefaultValues,
};

test("a server needs a name after trimming and a custom host needs an address", () => {
  expect(customServerSchema.safeParse({ ...custom, name: " " }).success).toBe(false);
  expect(customServerSchema.safeParse({ ...custom, ip: " " }).success).toBe(false);
  expect(
    providerServerSchema.safeParse({
      name: " ",
      regionSlug: "fra",
      integrationId: "do",
      sizeSlug: "small",
      tunnel: tunnelDefaultValues,
    }).success,
  ).toBe(false);
});

test("SSH requires credentials for the selected authentication method", () => {
  expect(customServerSchema.safeParse({ ...custom, password: "", agentKey: "key" }).success).toBe(
    false,
  );
  expect(customServerSchema.safeParse({ ...custom, authMethod: "agent" }).success).toBe(false);
  expect(
    customServerSchema.safeParse({ ...custom, authMethod: "agent", agentKey: "key", password: "" })
      .success,
  ).toBe(true);
});

test("the optional SSH port must fit a positive u16", () => {
  for (const port of ["", "1", "65535"])
    expect(customServerSchema.safeParse({ ...custom, port }).success).toBe(true);
  for (const port of ["0", "-1", "1.5", "65536", "1e3", "  "])
    expect(customServerSchema.safeParse({ ...custom, port }).success).toBe(false);
});
