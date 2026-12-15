import { execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { existsSync, mkdtempSync, readdirSync, realpathSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join, resolve } from "node:path";

// Build the app's test executable before isolating its toolchain search.
const home = realpathSync.native(mkdtempSync(join(tmpdir(), "starters-")));
for (const [kind, commit] of Object.entries({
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
for (const kind of ["go"]) {
  const profile = mkdtempSync(join(home, kind + "-home-"));
  const cwd=join(home,kind);
  const {spawn}=await import("node:child_process");
  console.log(cwd,profile,process.env.TEMP);
  execFileSync("openssl",["req","-x509","-newkey","rsa:2048","-nodes","-keyout","server.key","-out","server.crt","-subj","/CN=localhost"],{cwd});
  spawn("cmd.exe",["/d","/c","npm run dev:vite"],{cwd,stdio:"inherit",env:{...env,PATH:path,HOME:profile,USERPROFILE:profile,APP_URL:"https://site.dev.localhost",VITE_DEV_SERVER_CERT:join(cwd,"server.crt"),VITE_DEV_SERVER_KEY:join(cwd,"server.key"),LARAVEL_BYPASS_ENV_CHECK:"1",DEBUG:"vite:resolve,vite:time"}});
  await new Promise(r=>setTimeout(r,16000));
  for(const args of [[],["-H","Accept:","-H","User-Agent:"]]){
    console.log(execFileSync("curl.exe",["-ski",...args,"https://localhost:5173/@vite/client"],{encoding:"utf8"}).slice(0,400));
  }
  process.exit(0)
}
