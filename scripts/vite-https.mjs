import assert from "node:assert/strict";
import { readFile, writeFile, access } from "node:fs/promises";
import { createServer } from "node:https";
import { createRequire } from "node:module";
import { spawn } from "node:child_process";
import { setTimeout as delay } from "node:timers/promises";
import { once } from "node:events";
import path from "node:path";
import { fileURLToPath } from "node:url";

// Run in an isolated copy of the Rust starter. Read exactly the URL the
// Laravel plugin publishes, including the host selected by its HMR config.
const { webkit } = createRequire(path.resolve("package.json"))("playwright");
const key = await readFile(process.env.VITE_DEV_SERVER_KEY);
const cert = await readFile(process.env.VITE_DEV_SERVER_CERT);
// How the app starts Vite, ADR 0030. The page stays on its own host.
// The starter names localhost as its own host, which would hide a config that
// publishes nothing.
const starter = await readFile("vite.config.ts", "utf8");
assert.match(starter, /^ *host: 'localhost',\n/m);
await writeFile("vite.config.ts", starter.replace(/^ *host: 'localhost',\n/m, ""));
const config = fileURLToPath(
  new URL("../src-tauri/src/domain/projects/processes/vite.localhost.mjs", import.meta.url),
);
const vite = spawn("npm", ["run", "dev:vite", "--", "--config", config], {
  stdio: "inherit",
  detached: true,
});
let browser;
let app;
try {
  for (let attempt = 0; attempt < 300; attempt++) {
    if (vite.exitCode !== null) throw new Error("Vite exited before publishing public/hot");
    if (
      await access("public/hot").then(
        () => true,
        () => false,
      )
    )
      break;
    await delay(200);
  }
  const hot = new URL((await readFile("public/hot", "utf8")).trim());
  assert.equal(hot.protocol, "https:");
  assert.equal(hot.hostname, "localhost");
  const asset = new URL("/@vite/client", hot);
  console.log("Published Vite client", asset.href);
  app = createServer({ cert, key }, (_request, response) => {
    response.setHeader("Content-Type", "text/html");
    response.end(`<!doctype html><script type="module" src="${asset.href}"></script>`);
  });
  app.listen(0, "127.0.0.1");
  await once(app, "listening");
  browser = await webkit.launch();
  const page = await browser.newPage();
  const mixed = [];
  page.on("console", (message) => {
    if (/mixed content|insecure content/i.test(message.text())) mixed.push(message.text());
  });
  const [response] = await Promise.all([
    page.waitForResponse(asset.href),
    page.goto(`https://shop.dev.localhost:${app.address().port}/`),
  ]);
  assert.equal(response.status(), 200);
  assert.match(await response.text(), /createHotContext/);
  assert.deepEqual(mixed, []);
} finally {
  await browser?.close();
  app?.close();
  if (vite.exitCode === null) process.kill(-vite.pid, "SIGTERM");
}
