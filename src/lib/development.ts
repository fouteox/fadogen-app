import type { TFunction } from "i18next";
import type { DevelopmentIssue } from "@/bindings";

export function processLabel(t: TFunction, name: string) {
  const labels: Record<string, string> = {
    "dev:server": t("Server"),
    "dev:queue": t("Queue worker"),
    "dev:vite": "Vite",
    "dev:scheduler": t("Scheduler"),
    "dev:horizon": "Horizon",
    "dev:assets": t("Asset watcher"),
    "dev:messenger": "Messenger",
    "dev:reverb": "Reverb",
    "dev:ssr": "Inertia SSR",
    "dev:pail": "Pail",
  };
  return Object.hasOwn(labels, name) ? labels[name] : name;
}

export function processActionLabel(t: TFunction, name: string, start: boolean, server: boolean) {
  if (server) return start ? t("Start server") : t("Stop server");
  if (name === "dev:queue") return start ? t("Start queue worker") : t("Stop queue worker");
  if (name === "dev:scheduler") return start ? t("Start scheduler") : t("Stop scheduler");
  const label = processLabel(t, name);
  return start ? t("Start {{name}}", { name: label }) : t("Stop {{name}}", { name: label });
}

export function developmentIssue(t: TFunction, issue: DevelopmentIssue, url: string) {
  const messages: Record<DevelopmentIssue, string> = {
    invalidPackage: t("Check the JSON and scripts in package.json."),
    invalidComposer: t("Correct the JSON in composer.json."),
    missingDependencies: t("Install the frontend dependencies with the project’s package manager."),
    missingVendor: t("Install the PHP dependencies with composer install."),
    missingEnv: t("Create a local .env from the project template."),
    invalidEnv: t("Check the variable names, quotes and escapes in .env."),
    missingKey: t("Set a valid APP_KEY. Use key:generate only for a new application."),
    unsafeEnvironment: t(
      "Check APP_ENV. Only a local development environment can run these tools.",
    ),
    cachedConfig: t("Clear the cached application configuration to use the current .env."),
    urlMismatch: t("Set APP_URL to {{url}} in .env.", { url }),
    queueConfig: t("Check the queue connection. Configure other transports as manual processes."),
    databaseConfig: t("Check the local queue database, its port and the SQLite file if used."),
    redisConfig: t("Queue unavailable. Check REDIS_HOST, REDIS_PORT and REDIS_URL in .env."),
    reverbConfig: t("Check the Reverb credentials and local server port."),
    missingPcntl: t("Horizon and Pail require PHP with PCNTL."),
    ambiguousManager: t("Specify a supported packageManager in package.json or keep one lockfile."),
    unreadable: t("Check that project configuration files are readable, regular UTF-8 files."),
  };
  return messages[issue];
}
