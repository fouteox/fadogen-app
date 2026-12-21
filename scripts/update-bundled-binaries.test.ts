import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { expect, test } from "bun:test";
import pins from "../bundled-versions.json";
import { PLATFORM_CONFIGS } from "./bundled-assets.js";
import { planUpdate, selectRelease } from "./update-bundled-binaries.js";

const now = Date.parse("2026-12-19T12:00:00Z");
const mature = "2026-12-16T12:00:00Z";
const recent = "2026-12-16T12:00:01Z";
const container = readFileSync("containers/caddy/Containerfile", "utf8");
const ssh = readFileSync("src-tauri/src/domain/servers/deployment/workflow-ssh.sh", "utf8");
const sha = createHash("sha256").update("binary").digest("hex");
const platforms = Object.values(PLATFORM_CONFIGS);

function release(tag_name: string, names: string[] = []) {
  return {
    tag_name,
    draft: false,
    prerelease: false,
    published_at: mature,
    assets: names.map((name) => ({ name, digest: "sha256:" + sha, browser_download_url: "" })),
  };
}

test("the newest stable release must have spent 72 hours in the current major", () => {
  const candidates = [
    release("v3.0.0"),
    release("v2.12.0-beta.1"),
    release("v2.9.9"),
    { ...release("v2.11.12"), draft: true },
    { ...release("v2.11.13"), prerelease: true },
    { ...release("v2.11.11"), published_at: recent },
    release("v2.11.10"),
    release("v2.11.9"),
  ];
  expect(selectRelease("caddy", "2.11.8", candidates, now)?.tag_name).toBe("v2.11.10");
  expect(selectRelease("caddy", "2.11.10", candidates, now)).toBeUndefined();
  expect(selectRelease("cloudflared", "2026.12.2", [release("2027.1.0")], now)?.tag_name).toBe(
    "2027.1.0",
  );
});

function bump(version: string) {
  const parts = version.split(".");
  return [parts[0], parts[1], Number(parts[2]) + 1].join(".");
}

function upstream() {
  const version = bump(pins.caddy);
  const archives = platforms.map((p) => `caddy_${version}_${p.caddyAsset}`);
  const caddy = release("v" + version, [...archives, `caddy_${version}_checksums.txt`]);
  const cloudflared = release(
    bump(pins.cloudflared),
    platforms.map((p) => p.cloudflaredAsset),
  );
  const mailpit = release(
    bump(pins.mailpit),
    platforms.map((p) => p.mailpitAsset),
  );
  const image = {
    digest: "sha256:" + "a".repeat(64),
    tag_last_pushed: mature,
    images: ["amd64", "arm64"].map((architecture) => ({ os: "linux", architecture })),
  };
  const data = {
    caddy: [caddy],
    mailpit: [mailpit],
    cloudflared: [cloudflared],
    image,
    binary: "binary",
    sums: archives.map((name) => "b".repeat(128) + "  " + name).join("\n"),
    async get(url: string) {
      const { origin, pathname } = new URL(url);
      if (
        origin === "https://hub.docker.com" &&
        pathname.startsWith("/v2/namespaces/library/repositories/caddy/tags/")
      ) {
        return Response.json(image);
      }
      if (origin === "https://github.com") {
        if (pathname.endsWith("_checksums.txt")) return new Response(data.sums);
        if (pathname.endsWith("/cloudflared-linux-amd64")) return new Response(data.binary);
      }
      if (origin === "https://api.github.com") {
        for (const key of ["caddy", "cloudflared", "mailpit"] as const) {
          if (pathname.endsWith(`/${key}/releases`)) return Response.json(data[key]);
        }
      }
      throw new Error(url);
    },
  };
  return data;
}

test("one proposal synchronizes the real templates and a second run produces no diff", async () => {
  const { get } = upstream();
  const result = await planUpdate(pins, container, ssh, now, get);
  const version = bump(pins.caddy);
  expect(result.pins).toEqual({
    caddy: version,
    php: pins.php,
    mailpit: bump(pins.mailpit),
    cloudflared: bump(pins.cloudflared),
  });
  expect(result.container).toContain(`ARG FADOGEN_CADDY_VERSION=${version}\n`);
  for (const variant of ["builder", "alpine"]) {
    expect(result.container).toContain(`caddy:${version}-${variant}@sha256:${"a".repeat(64)}`);
  }
  expect(result.ssh).toContain(`/download/${result.pins.cloudflared}/cloudflared-linux-amd64`);
  expect(result.ssh).toContain(`${sha} "$ssh_dir/cloudflared" | sha256sum --check`);
  expect(await planUpdate(result.pins, result.container, result.ssh, now, get)).toEqual({
    ...result,
    notes: [],
  });
});

test("rebuilt Caddy images respect their own cooldown even without a new release", async () => {
  const data = upstream();
  data.caddy = [];
  data.image.tag_last_pushed = recent;
  const waiting = await planUpdate(pins, container, ssh, now, data.get);
  expect(waiting.container).toBe(container);
  expect(waiting.pins.mailpit).toBe(bump(pins.mailpit));
  data.image.tag_last_pushed = mature;
  const ready = await planUpdate(pins, container, ssh, now, data.get);
  expect(ready.pins.caddy).toBe(pins.caddy);
  expect(ready.container).toContain(`caddy:${pins.caddy}-builder@${data.image.digest}`);
});

test("an incomplete platform matrix or invalid checksum prevents a proposal", async () => {
  const data = upstream();
  const run = () => planUpdate(pins, container, ssh, now, data.get);
  data.mailpit[0].assets = data.mailpit[0].assets.filter(
    (a) => a.name !== "mailpit-windows-arm64.zip",
  );
  await expect(run()).rejects.toThrow("mailpit-windows-arm64.zip");
  data.cloudflared[0].assets[0].digest = "sha256:bad";
  await expect(run()).rejects.toThrow("no sha256");
  data.sums = "";
  await expect(run()).rejects.toThrow("checksum not found");
  data.image.digest = "sha256:bad";
  await expect(run()).rejects.toThrow("Invalid image digest");
  data.image.digest = "sha256:" + sha;
  data.image.images.pop();
  await expect(run()).rejects.toThrow("lacks linux/arm64");
});

test("cloudflared must match the published digest and the SSH template must have exactly one pin", async () => {
  const data = upstream();
  await expect(planUpdate(pins, container, ssh + ssh, now, data.get)).rejects.toThrow(
    "exactly one pin",
  );
  data.binary = "corrupted";
  await expect(planUpdate(pins, container, ssh, now, data.get)).rejects.toThrow("SHA256 mismatch");
});
