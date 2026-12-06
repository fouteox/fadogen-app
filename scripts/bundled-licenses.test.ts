import fs from "fs";
import os from "os";
import path from "path";
import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import {
  FRONTEND_NOTICE,
  bundledLicensePath,
  copyArchiveLicense,
  stageFrontendNotice,
  writeLicenseText,
} from "./bundled-licenses";

let workDir = "";

beforeEach(() => {
  workDir = fs.mkdtempSync(path.join(os.tmpdir(), "bundled-licenses-"));
});

afterEach(() => {
  fs.rmSync(workDir, { recursive: true, force: true });
});

describe("bundledLicensePath", () => {
  test("places each component under licenses/<component>/LICENSE", () => {
    expect(bundledLicensePath("src-tauri/resources", "caddy")).toBe(
      path.join("src-tauri/resources", "licenses", "caddy", "LICENSE"),
    );
  });
});

describe("copyArchiveLicense", () => {
  test("copies the LICENSE shipped next to the binary", () => {
    const extracted = path.join(workDir, "extracted");
    fs.mkdirSync(extracted);
    fs.writeFileSync(path.join(extracted, "caddy"), "binary");
    fs.writeFileSync(path.join(extracted, "LICENSE"), "Apache License 2.0");
    const destination = bundledLicensePath(path.join(workDir, "resources"), "caddy");

    copyArchiveLicense(extracted, destination, "Caddy");

    expect(fs.readFileSync(destination, "utf8")).toBe("Apache License 2.0");
  });

  test("fails when the archive ships no LICENSE", () => {
    const extracted = path.join(workDir, "extracted");
    fs.mkdirSync(extracted);
    fs.writeFileSync(path.join(extracted, "mailpit"), "binary");
    const destination = bundledLicensePath(path.join(workDir, "resources"), "mailpit");

    expect(() => copyArchiveLicense(extracted, destination, "Mailpit")).toThrow(
      "Mailpit: the archive ships no LICENSE file",
    );
    expect(fs.existsSync(destination)).toBe(false);
  });
});

describe("writeLicenseText", () => {
  test("writes a license fetched on its own", () => {
    const destination = bundledLicensePath(path.join(workDir, "resources"), "cloudflared");

    writeLicenseText("Apache License\nVersion 2.0\n", destination, "Cloudflared");

    expect(fs.readFileSync(destination, "utf8")).toBe("Apache License\nVersion 2.0\n");
  });

  test("fails on an empty body", () => {
    const destination = bundledLicensePath(path.join(workDir, "resources"), "cloudflared");

    expect(() => writeLicenseText(" \n", destination, "Cloudflared")).toThrow(
      "Cloudflared: the license text is empty",
    );
    expect(fs.existsSync(destination)).toBe(false);
  });
});

describe("stageFrontendNotice", () => {
  test("copies the notice Vite wrote into the resources", () => {
    const dist = path.join(workDir, "dist");
    const resources = path.join(workDir, "resources");
    fs.mkdirSync(path.dirname(path.join(dist, FRONTEND_NOTICE)), { recursive: true });
    fs.writeFileSync(path.join(dist, FRONTEND_NOTICE), "# Licenses");

    stageFrontendNotice(dist, resources);

    expect(fs.readFileSync(path.join(resources, "licenses", "frontend.md"), "utf8")).toBe(
      "# Licenses",
    );
  });

  test("fails when the build wrote no notice", () => {
    const resources = path.join(workDir, "resources");

    expect(() => stageFrontendNotice(path.join(workDir, "dist"), resources)).toThrow(
      "check build.license in vite.config.ts",
    );
    expect(fs.existsSync(path.join(resources, FRONTEND_NOTICE))).toBe(false);
  });
});
