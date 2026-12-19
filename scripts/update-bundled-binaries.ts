import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import {
  CADDY_REPO,
  CLOUDFLARED_REPO,
  MAILPIT_REPO,
  PLATFORM_CONFIGS,
  caddyChecksum,
  checksumFromDigest,
} from "./bundled-assets.ts";
import type { GitHubRelease } from "./types/index.js";

const repos = { caddy: CADDY_REPO, cloudflared: CLOUDFLARED_REPO, mailpit: MAILPIT_REPO };
type Program = keyof typeof repos;
type Release = GitHubRelease & { draft: boolean; prerelease: boolean; published_at: string };
type Image = {
  digest: string;
  tag_last_pushed: string;
  images: { os: string; architecture: string }[];
};
type Pins = typeof import("../bundled-versions.json");
const cooldown = 72 * 60 * 60 * 1000;
const platforms = Object.values(PLATFORM_CONFIGS);

function mature(date: string, now: number): boolean {
  const time = Date.parse(date);
  if (!Number.isFinite(time)) throw new Error("Missing or invalid publication date");
  return time <= now - cooldown;
}

export function selectRelease(program: Program, current: string, releases: Release[], now: number) {
  const pattern = program === "cloudflared" ? /^\d{4}\.\d+\.\d+$/ : /^v\d+\.\d+\.\d+$/;
  const tag = program === "caddy" ? `v${current}` : current;
  if (!pattern.test(tag)) throw new Error(`Invalid ${program} pin`);
  let latest: Release | undefined;
  for (const release of releases) {
    if (release.draft !== false || release.prerelease !== false || !pattern.test(release.tag_name))
      continue;
    if (!mature(release.published_at, now)) continue;
    // Cloudflared's first component is a calendar year.
    if (program !== "cloudflared" && release.tag_name.split(".")[0] !== tag.split(".")[0]) continue;
    if (release.tag_name.localeCompare(latest?.tag_name ?? tag, "en", { numeric: true }) > 0)
      latest = release;
  }
  return latest;
}

function asset(release: Release, name: string) {
  const found = release.assets.find((entry) => entry.name === name);
  if (!found) throw new Error(`${release.tag_name} lacks ${name}`);
  return found;
}

function replacePin(text: string, pattern: RegExp, replacement: string) {
  const matches = text.match(pattern);
  if (matches?.length !== 1) throw new Error(`Expected exactly one pin matching ${pattern}`);
  return text.replace(matches[0], replacement);
}

function updateSsh(text: string, current: string, version: string, digest: string) {
  const url = `https://github.com/${CLOUDFLARED_REPO}/releases/download`;
  const name = "cloudflared-linux-amd64";
  const updated = replacePin(
    text,
    new RegExp(
      `https://github[.]com/${CLOUDFLARED_REPO}/releases/download/${current.replaceAll(".", "[.]")}/${name}$`,
      "gm",
    ),
    `${url}/${version}/${name}`,
  );
  return replacePin(
    updated,
    /(?<= )[0-9a-f]{64}(?= "\$ssh_dir\/cloudflared" \| sha256sum --check)/g,
    digest,
  );
}

function updateContainer(
  text: string,
  current: string,
  version: string,
  builder: string,
  alpine: string,
) {
  const arg = "ARG FADOGEN_CADDY_VERSION=";
  const old = current.replaceAll(".", "[.]");
  let updated = replacePin(text, new RegExp(`^${arg}${old}$`, "gm"), arg + version);
  for (const [variant, digest] of Object.entries({ builder, alpine })) {
    updated = replacePin(
      updated,
      new RegExp(`docker[.]io/library/caddy:${old}-${variant}@sha256:[0-9a-f]{64}(?=\\s|$)`, "g"),
      `docker.io/library/caddy:${version}-${variant}@${digest}`,
    );
  }
  return updated;
}

type Request = (url: string) => Promise<Response>;

async function request(url: string) {
  const headers: Record<string, string> = {};
  if (url.startsWith("https://api.github.com/") && process.env.GITHUB_TOKEN) {
    headers.Authorization = `Bearer ${process.env.GITHUB_TOKEN}`;
  }
  const response = await fetch(url, { headers, signal: AbortSignal.timeout(60000) });
  if (!response.ok) throw new Error(`HTTP ${response.status} for ${url}`);
  return response;
}

async function caddyImage(tag: string, now: number, get: Request) {
  const url = `https://hub.docker.com/v2/namespaces/library/repositories/caddy/tags/${tag}`;
  const image = (await (await get(url)).json()) as Image;
  if (!/^sha256:[0-9a-f]{64}$/.test(image.digest))
    throw new Error(`Invalid image digest for ${tag}`);
  for (const arch of ["amd64", "arm64"]) {
    if (!image.images.some((entry) => entry.os === "linux" && entry.architecture === arch)) {
      throw new Error(`caddy:${tag} lacks linux/${arch}`);
    }
  }
  return mature(image.tag_last_pushed, now) ? image.digest : null;
}

export async function planUpdate(
  pins: Pins,
  container: string,
  ssh: string,
  now: number,
  get: Request = request,
) {
  const next = { ...pins };
  const notes: string[] = [];
  for (const program of Object.keys(repos) as Program[]) {
    const repo = repos[program];
    const response = await get(`https://api.github.com/repos/${repo}/releases?per_page=30`);
    const release = selectRelease(
      program,
      pins[program],
      (await response.json()) as Release[],
      now,
    );
    const base = `https://github.com/${repo}/releases`;
    if (program === "caddy") {
      const version = release?.tag_name.slice(1) ?? pins.caddy;
      // The base images can be rebuilt even when the binary has not changed.
      const builder = await caddyImage(`${version}-builder`, now, get);
      const alpine = await caddyImage(`${version}-alpine`, now, get);
      if (!builder || !alpine) {
        console.log("Deferring Caddy until both image indexes are at least 72 hours old.");
        continue;
      }
      if (release) {
        const name = `caddy_${version}_checksums.txt`;
        asset(release, name);
        const sums = await (await get(`${base}/download/v${version}/${name}`)).text();
        for (const platform of platforms) {
          const file = `caddy_${version}_${platform.caddyAsset}`;
          asset(release, file);
          caddyChecksum(sums, file);
        }
      }
      const updated = updateContainer(container, pins.caddy, version, builder, alpine);
      if (container !== updated)
        notes.push(
          `- Caddy ${version} image indexes: builder \`${builder}\`, alpine \`${alpine}\`.`,
        );
      container = updated;
      next.caddy = version;
    } else if (release) {
      for (const platform of platforms) {
        const name = program === "mailpit" ? platform.mailpitAsset : platform.cloudflaredAsset;
        checksumFromDigest(asset(release, name), program);
      }
      if (program === "cloudflared") {
        const name = "cloudflared-linux-amd64";
        const digest = checksumFromDigest(asset(release, name), program).hex;
        const binary = await get(`${base}/download/${release.tag_name}/${name}`);
        if (
          createHash("sha256")
            .update(new Uint8Array(await binary.arrayBuffer()))
            .digest("hex") !== digest
        ) {
          throw new Error(`SHA256 mismatch for ${name}`);
        }
        ssh = updateSsh(ssh, pins.cloudflared, release.tag_name, digest);
      }
      next[program] = release.tag_name;
    }
    if (release)
      notes.push(
        `- ${program}: ${pins[program]} to [${next[program]}](${base}/tag/${release.tag_name}).`,
      );
  }
  return { pins: next, container, ssh, notes };
}

if (import.meta.main) {
  const manifest = "bundled-versions.json";
  const container = "containers/caddy/Containerfile";
  const ssh = "src-tauri/src/domain/servers/deployment/workflow-ssh.sh";
  const read = (file: string) => readFileSync(file, "utf8");
  const plan = await planUpdate(JSON.parse(read(manifest)), read(container), read(ssh), Date.now());
  console.log(plan.notes.join("\n") || "No eligible updates.");
  if (plan.notes.length && process.argv.includes("--write")) {
    writeFileSync(manifest, JSON.stringify(plan.pins, null, 2) + "\n");
    writeFileSync(container, plan.container);
    writeFileSync(ssh, plan.ssh);
  }
}
