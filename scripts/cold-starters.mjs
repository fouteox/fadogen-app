import { execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { existsSync, mkdtempSync, readdirSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join, resolve } from "node:path";

// Build the app's test executable before isolating its toolchain search.
const cargo = execFileSync(
  "cargo",
  ["test", "--locked", "--lib", "--no-run", "--message-format=json"],
  {
    cwd: resolve("src-tauri"),
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
    stdio: ["ignore", "pipe", "inherit"],
  },
);
const binary = cargo
  .trim()
  .split("\n")
  .map((line) => JSON.parse(line))
  .find((item) => item.target?.name === "fadogen_lib" && item.executable)?.executable;
if (!binary) throw new Error("Missing Fadogen test executable");
const home = mkdtempSync(join(tmpdir(), "starters-"));
for (const [kind, commit] of Object.entries({
  rust: "fbfe5334914f8dcb3808d6ca4233a80dc5bbc2a2",
  go: "f04156e0c1a15fc3498be0d88fcff4e9c3b1f1e5",
})) {
  const cwd = join(home, kind);
  execFileSync("git", ["init", cwd], { stdio: "inherit" });
  execFileSync("git", ["fetch", "--depth=1", `https://github.com/laravel/${kind}.git`, commit], {
    cwd,
    stdio: "inherit",
  });
  execFileSync("git", ["checkout", "--detach", "FETCH_HEAD"], { cwd, stdio: "inherit" });
  writeFileSync(
    join(cwd, ".env"),
    [
      "APP_ENV=local",
      `APP_KEY=base64:${randomBytes(32).toString("base64")}`,
      "SESSION_DRIVER=memory",
      "CACHE_STORE=memory",
      "QUEUE_CONNECTION=sync",
      "",
    ].join("\n"),
  );
  if (process.platform === "win32")
    execFileSync("cmd.exe", ["/d", "/c", "npm ci"], { cwd, stdio: "inherit" });
  else execFileSync("npm", ["ci"], { cwd, stdio: "inherit" });
}
const tools = ["cargo", "rustup", "rustc", "go", "laravel"];
// A distribution may install Go in /usr/bin alongside cc and the shell.
// Keep the system tools in those mixed directories in the isolated PATH.
const hidden = new Set(tools.flatMap((tool) => ["", ".exe", ".cmd"].map((ext) => tool + ext)));
const path = [...new Set(process.env.PATH.split(delimiter).filter(Boolean))]
  .flatMap((dir) => {
    if (![...hidden].some((tool) => existsSync(join(dir, tool)))) return [dir];
    if (process.platform === "win32") return [];
    const bin = mkdtempSync(join(home, "bin-"));
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      if (!entry.isDirectory() && !hidden.has(entry.name))
        symlinkSync(join(dir, entry.name), join(bin, entry.name));
    }
    return [bin];
  })
  .join(delimiter);
if (process.platform !== "win32")
  execFileSync("cc", ["--version"], { env: { ...process.env, PATH: path }, stdio: "inherit" });
const env = { ...process.env };
for (const key of Object.keys(env)) {
  if (
    /^(path|gopath|goroot|rustup_toolchain|cargo_target_dir|rustc|rustflags|cargo_build_target)$/i.test(
      key,
    )
  )
    delete env[key];
}
const failures = [];
for (const kind of ["go", "rust"]) {
  const profile = mkdtempSync(join(home, kind + "-home-"));
  try {
    execFileSync(
      binary,
      [
        "--ignored",
        "--exact",
        "domain::services::caddy::cold_starters::cold_laravel_starters",
        "--nocapture",
      ],
      {
        stdio: "inherit",
        env: {
          ...env,
          PATH: path,
          HOME: profile,
          USERPROFILE: profile,
          CARGO_HOME: join(profile, ".cargo"),
          RUSTUP_HOME: join(profile, ".rustup"),
          FADOGEN_STARTER: join(home, kind),
          LARAVEL_BYPASS_ENV_CHECK: "1",
        },
      },
    );
  } catch (error) {
    failures.push(error);
  }
}
if (failures.length) throw new AggregateError(failures, "Laravel starter qualification failed");
