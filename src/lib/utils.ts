import i18n from "@/i18n";
import { clsx, type ClassValue } from "clsx";
import { twMerge } from "tailwind-merge";
import { isAppError } from "@/types";

export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs));
}

/** Formats an RFC3339 date as a short, locale-aware day/month/year string. */
export function formatShortDate(dateStr: string): string {
  return new Date(dateStr).toLocaleDateString(navigator.language, {
    day: "numeric",
    month: "short",
    year: "numeric",
  });
}

/**
 * Formats a `YYYY-MM-DD` calendar day like `formatShortDate`. The day is
 * built in local time: parsed as an ISO string it would be UTC midnight,
 * which a time zone behind UTC shows as the day before.
 */
export function formatCalendarDay(day: string, locale = navigator.language): string {
  const [year, month, date] = day.split("-").map(Number);
  return new Date(year, month - 1, date).toLocaleDateString(locale, {
    day: "numeric",
    month: "short",
    year: "numeric",
  });
}

/** Coerce a dynamic interpolation value to a string i18next can display. */
function interp(value: unknown): string {
  return value == null ? "" : String(value);
}

/**
 * Maps an error `kind` to a static i18n key, passing each key's interpolation
 * values explicitly so both the key and its placeholders are type-checked
 * against the generated resources. Returns null for unknown kinds (the caller
 * then falls back to the raw message).
 */
function translateAppError(kind: string, args: Record<string, unknown>): string | null {
  switch (kind) {
    // InfraError
    case "database":
      return i18n.t("Database error: {{detail}}", { detail: interp(args.detail) });
    case "migration":
      return i18n.t("Database migration failed: {{detail}}", { detail: interp(args.detail) });
    case "io":
      return i18n.t("I/O error: {{detail}}", { detail: interp(args.detail) });
    case "path":
      return i18n.t("Path error: {{detail}}", { detail: interp(args.detail) });
    case "download":
      return i18n.t("Download error: {{detail}}", { detail: interp(args.detail) });
    case "downloadNotFound":
      return i18n.t("Nothing published at {{path}}", { path: interp(args.path) });
    case "inUse":
      return i18n.t("A program outside Fadogen holds {{path}}: close it, then try again", {
        path: interp(args.path),
      });
    case "keyring":
      return i18n.t("Keyring error: {{detail}}", { detail: interp(args.detail) });
    case "ssh":
      return i18n.t("SSH error: {{detail}}", { detail: interp(args.detail) });
    // ServiceError
    case "portInUse":
      return i18n.t("Port {{port}} is already in use by {{processInfo}}", {
        port: interp(args.port),
        processInfo: interp(args.processInfo),
      });
    case "portManaged":
      return i18n.t(
        "Port {{port}} is already in use by {{processInfo}}. To stop the {{service}} service and disable automatic startup, run `{{command}}`.",
        {
          port: interp(args.port),
          processInfo: interp(args.processInfo),
          service: interp(args.service),
          command: interp(args.command),
        },
      );
    case "portPublished":
      return i18n.t(
        "Port {{port}} is already in use by {{processInfo}}. Use `{{command}}` to find the container and stop it, or quit {{service}}.",
        {
          port: interp(args.port),
          processInfo: interp(args.processInfo),
          service: interp(args.service),
          command: interp(args.command),
        },
      );
    case "portHeldBySystemWithHttpSysClients":
      return i18n.t(
        "Port {{port}} is held by Windows itself, the System process. Most often that is HTTP.sys, the HTTP server of Windows, listening for another program; of the programs known to serve through it, this computer runs {{programs}}. `netsh http show servicestate view=requestq` lists the address each program registered with it",
        { port: interp(args.port), programs: interp(args.programs) },
      );
    case "portHeldBySystem":
      return i18n.t(
        "Port {{port}} is held by Windows itself, the System process. Most often that is HTTP.sys, the HTTP server of Windows, listening for another program. `netsh http show servicestate view=requestq` lists the address each program registered with it",
        { port: interp(args.port) },
      );
    case "serviceNotFound":
      return i18n.t("Service not found: {{id}}", { id: interp(args.id) });
    case "serviceAlreadyRunning":
      return i18n.t("Service {{id}} is already running", { id: interp(args.id) });
    case "serviceNotRunning":
      return i18n.t("Service {{id}} is not running", { id: interp(args.id) });
    case "serviceInitFailed":
      return i18n.t("Service initialization failed: {{detail}}", { detail: interp(args.detail) });
    case "missingSharedLibrary":
      return i18n.t(
        "{{service}} cannot start: the shared library {{library}} is missing from this system",
        { service: interp(args.service), library: interp(args.library) },
      );
    case "podmanNotInstalled":
      return i18n.t("Podman is not installed");
    case "wslUnavailable":
      return i18n.t(
        "WSL 2 is not available on this computer; run `{{command}}` yourself in an administrator terminal",
        { command: interp(args.command) },
      );
    case "podmanTooOld":
      return i18n.t("Podman {{version}} is too old, {{minimum}} or later is required", {
        version: interp(args.version),
        minimum: interp(args.minimum),
      });
    case "defaultPhpTooOld":
      return i18n.t(
        "{{service}} needs PHP {{minimum}} or later, and the default version is PHP {{version}}",
        {
          service: interp(args.service),
          minimum: interp(args.minimum),
          version: interp(args.version),
        },
      );
    case "containerModeUnsupportedPlatform":
      return i18n.t(
        "Container mode is only available on Linux, on Windows x64 and on macOS with Apple silicon",
      );
    case "userSystemdUnavailable":
      return i18n.t("The systemd of your session does not answer: {{detail}}", {
        detail: interp(args.detail),
      });
    case "quadletGeneratorMissing":
      return i18n.t("systemd does not find the Quadlet generator of Podman");
    case "wslProbeFailed":
      return i18n.t("WSL could not be probed: {{detail}}", { detail: interp(args.detail) });
    case "podmanProbeFailed":
      return i18n.t("Podman could not be probed: {{detail}}", { detail: interp(args.detail) });
    case "machineUnavailable":
      return i18n.t("The Podman Machine is unavailable: {{detail}}", {
        detail: interp(args.detail),
      });
    case "machineAbsent":
      return i18n.t(
        "The default Podman Machine does not exist; switch a project back to Container mode to create it",
      );
    case "machineStartTimedOut":
      return i18n.t(
        "The Podman Machine did not finish starting within 5 minutes; if it was cut off during its first boot, remove it with `podman machine rm -f` and switch a project to Container mode to create it again",
      );
    case "machineUnreachable":
      return i18n.t(
        "The Podman Machine reads running but refuses every command: {{detail}}; remove it with `podman machine rm -f` and switch a project to Container mode to create it again",
        { detail: interp(args.detail) },
      );
    case "unitFailed":
      return i18n.t("Unit {{name}} failed: {{detail}}", {
        name: interp(args.name),
        detail: interp(args.detail),
      });
    case "imagePullFailed":
      return i18n.t("Pulling image {{name}} failed: {{detail}}", {
        name: interp(args.name),
        detail: interp(args.detail),
      });
    case "noFrankenphpImage":
      return i18n.t(
        "No FrankenPHP image exists for PHP {{version}}: project {{name}} cannot run in Container mode",
        {
          version: interp(args.version),
          name: interp(args.name),
        },
      );
    case "gestureSuperseded":
      return i18n.t("The gesture was superseded by a newer one; the latest state stands");
    case "nativePlanNotAccepted":
      return i18n.t(
        "Coming back to the Native mode needs services this machine does not run yet; validate the plan first",
      );
    case "phpUnavailableNatively":
      return i18n.t(
        "PHP {{version}} has no native build on this system: the project stays in the Container mode",
        { version: interp(args.version) },
      );
    case "phpEndOfLifeNatively":
      return i18n.t(
        "PHP {{version}} is past its end of life and has no native build to install: the project stays in the Container mode",
        { version: interp(args.version) },
      );
    case "noDatastoreImage":
      return i18n.t(
        "No image is pinned for {{service}} {{version}}: project {{name}} cannot run in Container mode",
        {
          service: interp(args.service),
          version: interp(args.version),
          name: interp(args.name),
        },
      );
    case "noFrankenphpImageForDefault":
      return i18n.t(
        "No FrankenPHP image exists for PHP {{version}}: it cannot be the default version in Container mode",
        { version: interp(args.version) },
      );
    case "dataCopyFailed":
      return i18n.t("The data of {{name}} could not be copied: {{detail}}", {
        name: interp(args.name),
        detail: interp(args.detail),
      });
    case "untrustedPostgresExtensions":
      return i18n.t(
        "The data of {{name}} was not copied: its native database uses extensions only a superuser can create, {{extensions}}. Drop them from the native database, then relaunch the app or switch the project again",
        {
          name: interp(args.name),
          extensions: interp(args.extensions),
        },
      );
    case "schemaLoadFailed":
      return i18n.t("The schema dump of {{name}} could not be loaded: {{detail}}", {
        name: interp(args.name),
        detail: interp(args.detail),
      });
    case "copyDueTokenNotWritten":
      return i18n.t(
        "The copy-due token of {{name}} could not be written, the project keeps its mode: {{detail}}",
        {
          name: interp(args.name),
          detail: interp(args.detail),
        },
      );
    case "pathCachesNotPurged":
      return i18n.t(
        "The cache at {{path}} could not be purged, the project keeps its mode: {{detail}}",
        {
          path: interp(args.path),
          detail: interp(args.detail),
        },
      );
    case "writeProbeFailed":
      return i18n.t(
        "A container could not write through the shared mount at {{path}}: {{detail}}",
        {
          path: interp(args.path),
          detail: interp(args.detail),
        },
      );
    case "untranslatablePath":
      return i18n.t("The project path {{path}} has no name inside the Machine: {{detail}}", {
        path: interp(args.path),
        detail: interp(args.detail),
      });
    case "tunnelUnavailableInContainerMode":
      return i18n.t(
        "A project in Container mode cannot open a local tunnel; tunnels will come with the projects in containers",
      );
    case "tunnelAlreadyActive":
      return i18n.t("Tunnel already active for project {{id}}", { id: interp(args.id) });
    case "tunnelTimeout":
      return i18n.t("Tunnel startup timed out");
    case "tunnelStartFailed":
      return i18n.t("Tunnel startup failed: {{detail}}", { detail: interp(args.detail) });
    case "cloudflaredNotFound":
      return i18n.t("cloudflared binary not found");
    case "configGeneration":
      return i18n.t("Config generation failed: {{detail}}", { detail: interp(args.detail) });
    case "pki":
      return i18n.t("PKI error: {{detail}}", { detail: interp(args.detail) });
    case "pkexecNotFound":
      return i18n.t(
        "pkexec was not found, so Fadogen cannot ask for the rights to trust its local certificate authority; install polkit, or run `{{command}}` yourself in a terminal",
        { command: interp(args.command) },
      );
    case "frankenphpDownloadFailed":
      return i18n.t("The FrankenPHP of PHP {{version}} could not be downloaded: {{detail}}", {
        version: interp(args.version),
        detail: interp(args.detail),
      });
    case "frankenphpDigestMismatch":
      return i18n.t(
        "The FrankenPHP downloaded for PHP {{version}} does not match the digest of its catalogue, so it was not installed",
        { version: interp(args.version) },
      );
    case "octaneCaddyfileUnusable":
      return i18n.t(
        "The Caddyfile of Octane at {{path}} has no {$CADDY_GLOBAL_OPTIONS} line or no frankenphp block, so its server cannot be kept on the loopback",
        { path: interp(args.path) },
      );
    case "nativeOctaneFailed":
      return i18n.t("The Octane server of {{name}} did not start: {{detail}}", {
        name: interp(args.name),
        detail: interp(args.detail),
      });
    case "capabilityToolNotFound":
      return i18n.t("getcap was not found, the port-binding capability of Caddy could not be read");
    case "capabilityUnreadable":
      return i18n.t("The port-binding capability of Caddy could not be read: {{detail}}", {
        detail: interp(args.detail),
      });
    case "invalidInput":
      return i18n.t("Invalid input: {{detail}}", { detail: interp(args.detail) });
    case "rustMissingXcodeTools":
      return i18n.t(
        "Rust needs the Xcode Command Line Tools. Open Rust in the sidebar to install them.",
      );
    case "rustMissingCc":
      return i18n.t(
        "A C compiler is required. Install build-essential on Debian or Ubuntu, or gcc on Fedora.",
      );
    case "rustMissingMsvc":
      return i18n.t(
        "Install Visual Studio Build Tools with the Desktop development with C++ workload.",
      );
    case "rustOutdated":
      return i18n.t(
        "This project requires Rust {{minimum}} or later. Open Rust in the sidebar to update it.",
        { minimum: interp(args.minimum) },
      );
    case "rustSelectionRequired":
      return i18n.t(
        "Select Rust {{minimum}} or later in rust-toolchain.toml or change the active rustup override or default, then check again.",
        { minimum: interp(args.minimum) },
      );
    case "garageBucketFailed":
      return i18n.t("garage bucket {{command}} failed: {{detail}}", {
        command: interp(args.command),
        detail: interp(args.detail),
      });
    case "bucketNameLength":
      return i18n.t("The bucket name {{name}} must be 3 to 63 characters long", {
        name: interp(args.name),
      });
    case "bucketNameCharacters":
      return i18n.t(
        "The bucket name {{name}} may only hold lowercase letters, digits, periods and hyphens",
        { name: interp(args.name) },
      );
    case "bucketNameEdges":
      return i18n.t("The bucket name {{name}} must begin and end with a letter or a digit", {
        name: interp(args.name),
      });
    case "bucketNameAdjacentPeriods":
      return i18n.t("The bucket name {{name}} must not hold two periods in a row", {
        name: interp(args.name),
      });
    case "bucketNameIpAddress":
      return i18n.t("The bucket name {{name}} must not be formatted as an IP address", {
        name: interp(args.name),
      });
    case "bucketNamePunycode":
      return i18n.t("No part of the bucket name {{name}} may begin with xn--", {
        name: interp(args.name),
      });
    case "bucketNameReservedPrefix":
      return i18n.t("The bucket name {{name}} must not begin with sthree- nor amzn-s3-demo-", {
        name: interp(args.name),
      });
    case "bucketNameReservedSuffix":
      return i18n.t("The bucket name {{name}} ends with a suffix S3 reserves", {
        name: interp(args.name),
      });
    case "versionNotFound":
      return i18n.t("{{service}} version {{version}} not found", {
        service: interp(args.service),
        version: interp(args.version),
      });
    case "alreadyInstalled":
      return i18n.t("{{name}} is already installed", { name: interp(args.name) });
    case "metadataUnavailable":
      return i18n.t("{{detail}} metadata unavailable", { detail: interp(args.detail) });
    case "notInstalled":
      return i18n.t("{{name}} is not installed", { name: interp(args.name) });
    case "shell":
      return i18n.t("Shell error: {{detail}}", { detail: interp(args.detail) });
    // ProjectError
    case "projectNotFound":
      return i18n.t("Project not found: {{id}}", { id: interp(args.id) });
    case "projectAlreadyExists":
      return i18n.t("Project already exists at path: {{path}}", { path: interp(args.path) });
    case "hostnameCollision":
      return i18n.t("Hostname collision: too many projects named {{name}}", {
        name: interp(args.name),
      });
    case "watcherError":
      return i18n.t("Directory watcher error: {{detail}}", { detail: interp(args.detail) });
    case "noFreePort":
      return i18n.t("No free container port in range {{start}}-{{end}}", {
        start: interp(args.start),
        end: interp(args.end),
      });
    case "serviceChangeInProgress":
      return i18n.t(
        "A database is being updated, reconfigured, stopped or removed; try again when it finishes",
      );
    case "generationFailed":
      return i18n.t("Project generation failed at step '{{step}}': {{detail}}", {
        step: interp(args.step),
        detail: interp(args.detail),
      });
    case "commandFailed":
      return i18n.t("Command '{{command}}' failed: {{detail}}", {
        command: interp(args.command),
        detail: interp(args.detail),
      });
    // TeamError
    case "teamNotFound":
      return i18n.t("Team not found: {{id}}", { id: interp(args.id) });
    case "memberAlreadyExists":
      return i18n.t("Member already exists: {{publicKey}}", { publicKey: interp(args.publicKey) });
    case "memberNotFound":
      return i18n.t("Member not found: {{publicKey}}", { publicKey: interp(args.publicKey) });
    case "notAdmin":
      return i18n.t("Admin rights required for: {{action}}", { action: interp(args.action) });
    case "cannotRemoveSelf":
      return i18n.t("Cannot remove yourself: {{detail}}", { detail: interp(args.detail) });
    case "lastAdmin":
      return i18n.t("Cannot remove or demote the last admin: {{detail}}", {
        detail: interp(args.detail),
      });
    case "notSeniorAdmin":
      return i18n.t(
        "{{name}} is an admin you cannot remove or demote: only the founder can, or an admin closer to the founder in the chain of invitations",
        { name: interp(args.name) },
      );
    case "noTeamSelected":
      return i18n.t("No team selected");
    case "invitationError":
      return i18n.t("Invitation error: {{detail}}", { detail: interp(args.detail) });
    case "sync":
      return i18n.t("Sync error: {{detail}}", { detail: interp(args.detail) });
    case "crypto":
      return i18n.t("Crypto error: {{detail}}", { detail: interp(args.detail) });
    case "crdt":
      return i18n.t("CRDT error: {{detail}}", { detail: interp(args.detail) });
    case "signatureInvalid":
      return i18n.t("Signature invalid: {{detail}}", { detail: interp(args.detail) });
    case "identity":
      return i18n.t("Identity error: {{detail}}", { detail: interp(args.detail) });
    // IdentityError
    case "blob":
      return i18n.t("Blob error: {{detail}}", { detail: interp(args.detail) });
    // IntegrationError
    case "integrationValidation":
      return i18n.t("Integration validation failed: {{detail}}", { detail: interp(args.detail) });
    case "cloudProviderError":
      return i18n.t("Cloud provider error: {{detail}}", { detail: interp(args.detail) });
    // ServerError
    case "serverValidation":
      return i18n.t("Server validation failed: {{detail}}", { detail: interp(args.detail) });
    // Dns01Error
    case "dns01HostWithoutZoneToken":
      return i18n.t(
        "The zone {{zone}} is hosted by {{host}}, whose API tokens cover a whole project and cannot be limited to one zone",
        { zone: interp(args.zone), host: interp(args.host) },
      );
    case "dns01HostWithoutModule":
      return i18n.t(
        "The zone {{zone}} is hosted by {{host}}, for which the production proxy carries no DNS module",
        { zone: interp(args.zone), host: interp(args.host) },
      );
    case "dns01UnknownHost":
      return i18n.t("The zone {{zone}} is served by unrecognized nameservers: {{nameservers}}", {
        zone: interp(args.zone),
        nameservers: interp(args.nameservers),
      });
    case "dns01MixedHosts":
      return i18n.t(
        "The zone {{zone}} is served by nameservers of several hosts: {{nameservers}}",
        {
          zone: interp(args.zone),
          nameservers: interp(args.nameservers),
        },
      );
    case "dns01ResolutionFailed":
      return i18n.t("Resolving the nameservers of {{name}} failed: {{detail}}", {
        name: interp(args.name),
        detail: interp(args.detail),
      });
    case "dns01ZoneNotFound":
      return i18n.t("No zone carrying NS records was found for {{name}}", {
        name: interp(args.name),
      });
    case "dns01TokenMissing":
      return i18n.t(
        "This server holds no {{provider}} DNS-01 token for the zone {{zone}}; deposit one first",
        { provider: interp(args.provider), zone: interp(args.zone) },
      );
    case "dns01AcmeEmailMissing":
      return i18n.t("DNS-01 needs the ACME email, set it in the settings first");
    default:
      return null;
  }
}

/**
 * Extracts a translated message from an unknown error.
 * Automatically translates AppError using the kind-based mapping for proper i18n extraction.
 */
export function getErrorMessage(error: unknown, fallback: string): string {
  if (isAppError(error)) {
    return translateAppError(error.kind, error.args ?? {}) ?? error.message;
  }
  if (error instanceof Error) {
    return error.message;
  }
  if (typeof error === "object" && error !== null && "message" in error) {
    return String((error as { message: unknown }).message);
  }
  if (typeof error === "string") {
    return error;
  }
  return fallback;
}
