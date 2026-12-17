// Vite starts with this file as its config, from the folder of a Laravel Rust
// or Laravel Go project. It is the config of the project, published on
// localhost: Safari sends any other name to iCloud Private Relay.
import { createRequire } from "node:module";
import path from "node:path";
import { pathToFileURL } from "node:url";

const project = createRequire(path.resolve("package.json"));
const { loadConfigFromFile } = await import(pathToFileURL(project.resolve("vite")).href);

const object = (value) => (typeof value === "object" && value !== null ? value : {});

// What the project chooses wins over localhost.
function publishedOnLocalhost(server = {}) {
  const host = object(server.ws).host ?? object(server.hmr).host ?? "localhost";
  return {
    ...server,
    host: server.host ?? "localhost",
    hmr: server.hmr === false ? false : { ...object(server.hmr), host },
  };
}

// Vite watches the config it was given, which is this file.
function restartOnChange(files) {
  return {
    name: "fadogen:project-config",
    configureServer({ watcher, restart }) {
      watcher.add([...files]);
      watcher.on("change", (file) => {
        if (files.has(path.resolve(file))) void restart();
      });
    },
  };
}

export default async (env) => {
  const loaded = await loadConfigFromFile(env);
  if (!loaded) return { server: publishedOnLocalhost() };
  const { config, dependencies } = loaded;
  const files = new Set([loaded.path, ...dependencies].map((file) => path.resolve(file)));
  return {
    ...config,
    server: publishedOnLocalhost(config.server),
    plugins: [...(config.plugins ?? []), restartOnChange(files)],
  };
};
