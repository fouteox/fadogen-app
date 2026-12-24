import { afterEach, describe, expect, test } from "bun:test";
import i18n from "@/i18n";
import type { AppError } from "@/bindings";
import { formatCalendarDay, getErrorMessage } from "./utils";

// What the backend serializes when the dynamic loader refuses PHP-FPM, as
// measured on Fedora 42.
const missingSharedLibrary: AppError = {
  kind: "missingSharedLibrary",
  message: "{{service}} cannot start: the shared library {{library}} is missing from this system",
  args: { service: "PHP-FPM 8.4", library: "libcrypt.so.1" },
};

describe("getErrorMessage on a missing shared library", () => {
  afterEach(async () => {
    await i18n.changeLanguage("en");
  });

  test("names the service and the library", () => {
    expect(getErrorMessage(missingSharedLibrary, "fallback")).toBe(
      "PHP-FPM 8.4 cannot start: the shared library libcrypt.so.1 is missing from this system",
    );
  });

  test("names them in French too", async () => {
    await i18n.changeLanguage("fr");

    const message = getErrorMessage(missingSharedLibrary, "fallback");

    expect(message).toContain("PHP-FPM 8.4");
    expect(message).toContain("libcrypt.so.1");
    expect(message).not.toContain("cannot start");
    expect(message).not.toContain("{{");
  });
});

// What the backend serializes when a Linux host has no pkexec to trust the
// local authority: the command does the same gestures through sudo.
const pkexecNotFound: AppError = {
  kind: "pkexecNotFound",
  message:
    "pkexec was not found, so Fadogen cannot ask for the rights to trust its local certificate authority; install polkit, or run `{{command}}` yourself in a terminal",
  args: {
    command:
      "sudo cp '/home/dev/root.crt' '/usr/local/share/ca-certificates/fadogen-local.crt' && sudo update-ca-certificates",
  },
};

describe("getErrorMessage on a Linux host without pkexec", () => {
  afterEach(async () => {
    await i18n.changeLanguage("en");
  });

  test("gives the sudo command in full", () => {
    expect(getErrorMessage(pkexecNotFound, "fallback")).toBe(
      "pkexec was not found, so Fadogen cannot ask for the rights to trust its local certificate authority; install polkit, or run `sudo cp '/home/dev/root.crt' '/usr/local/share/ca-certificates/fadogen-local.crt' && sudo update-ca-certificates` yourself in a terminal",
    );
  });

  test("keeps the command untranslated in French", async () => {
    await i18n.changeLanguage("fr");
    const message = getErrorMessage(pkexecNotFound, "fallback");
    expect(message).toContain("polkit");
    expect(message).toContain("&& sudo update-ca-certificates");
    expect(message).not.toContain("{{");
    expect(message).not.toContain("was not found");
  });
});

// What the backend serializes when a switch is refused over WSL, under
// Windows: the command is the one `wsl.exe` prints itself.
const wslUnavailable: AppError = {
  kind: "wslUnavailable",
  message:
    "WSL 2 is not available on this computer; run `{{command}}` yourself in an administrator terminal",
  args: { command: "wsl --update" },
};

const wslProbeFailed: AppError = {
  kind: "wslProbeFailed",
  message: "WSL could not be probed: {{detail}}",
  args: { detail: "`wsl --status` could not be read: timed out" },
};

describe("getErrorMessage on a refusal that comes from WSL", () => {
  afterEach(async () => {
    await i18n.changeLanguage("en");
  });

  test("names the command the user runs", () => {
    expect(getErrorMessage(wslUnavailable, "fallback")).toBe(
      "WSL 2 is not available on this computer; run `wsl --update` yourself in an administrator terminal",
    );
  });

  test("says of a probe that failed that WSL did, and never Podman", () => {
    const message = getErrorMessage(wslProbeFailed, "fallback");
    expect(message).toBe("WSL could not be probed: `wsl --status` could not be read: timed out");
    expect(message).not.toContain("Podman");
  });

  test("says both in French too", async () => {
    await i18n.changeLanguage("fr");
    for (const error of [wslUnavailable, wslProbeFailed]) {
      const message = getErrorMessage(error, "fallback");
      expect(message).toContain("WSL");
      expect(message).not.toContain("{{");
      // The detail is the backend's own English: only the sentence is translated.
      expect(message).not.toContain("could not be probed");
      expect(message).not.toContain("is not available");
    }
  });
});

// What the backend serializes when a switch is refused over systemd, under
// Linux.
const systemdRefusals: AppError[] = [
  {
    kind: "userSystemdUnavailable",
    message: "The systemd of your session does not answer: {{detail}}",
    args: { detail: "no bus" },
  },
  {
    kind: "quadletGeneratorMissing",
    message: "systemd does not find the Quadlet generator of Podman",
    args: {},
  },
];

describe("getErrorMessage on a refusal that comes from systemd", () => {
  afterEach(async () => {
    await i18n.changeLanguage("en");
  });

  test("is a sentence of its own in both languages", async () => {
    expect(systemdRefusals.map((error) => getErrorMessage(error, "fallback"))).toEqual([
      "The systemd of your session does not answer: no bus",
      "systemd does not find the Quadlet generator of Podman",
    ]);
    await i18n.changeLanguage("fr");
    expect(systemdRefusals.map((error) => getErrorMessage(error, "fallback"))).toEqual([
      "Le systemd de votre session ne répond pas : no bus",
      "systemd ne trouve pas le générateur Quadlet de Podman",
    ]);
  });
});

// What the backend serializes when a generation is refused because a
// database is being updated, reconfigured, stopped or removed.
const serviceChangeInProgress: AppError = {
  kind: "serviceChangeInProgress",
  message:
    "A database is being updated, reconfigured, stopped or removed; try again when it finishes",
  args: {},
};

describe("getErrorMessage on a generation refused during a database change", () => {
  afterEach(async () => {
    await i18n.changeLanguage("en");
  });

  test("says a database is changing and to try again", () => {
    expect(getErrorMessage(serviceChangeInProgress, "fallback")).toBe(
      "A database is being updated, reconfigured, stopped or removed; try again when it finishes",
    );
  });

  test("says it in French too", async () => {
    await i18n.changeLanguage("fr");

    const message = getErrorMessage(serviceChangeInProgress, "fallback");

    expect(message).not.toContain("being updated");
    expect(message).not.toContain("{{");
    expect(message).not.toBe("fallback");
  });
});

// The kind of each rule a bucket name can break, as the backend serializes it.
const bucketNameRules = [
  "bucketNameLength",
  "bucketNameCharacters",
  "bucketNameEdges",
  "bucketNameAdjacentPeriods",
  "bucketNameIpAddress",
  "bucketNamePunycode",
  "bucketNameReservedPrefix",
  "bucketNameReservedSuffix",
];

function invalidBucketName(kind: string): AppError {
  return { kind, message: "unused: the arm translates its own key", args: { name: "My_Bucket" } };
}

describe("getErrorMessage on a refused bucket name", () => {
  afterEach(async () => {
    await i18n.changeLanguage("en");
  });

  test("names the bucket and says which rule it breaks, one sentence per rule", () => {
    const messages = bucketNameRules.map((rule) =>
      getErrorMessage(invalidBucketName(rule), "fallback"),
    );

    for (const message of messages) {
      expect(message).toContain("My_Bucket");
      expect(message).not.toContain("{{");
      expect(message).not.toContain("unused");
    }
    expect(new Set(messages).size).toBe(bucketNameRules.length);
  });

  test("says it in French too", async () => {
    const english = bucketNameRules.map((rule) =>
      getErrorMessage(invalidBucketName(rule), "fallback"),
    );
    await i18n.changeLanguage("fr");

    bucketNameRules.forEach((rule, i) => {
      const message = getErrorMessage(invalidBucketName(rule), "fallback");
      expect(message).toContain("My_Bucket");
      expect(message).not.toContain("{{");
      expect(message).not.toBe(english[i]);
    });
  });
});

// What the backend serializes when a copy into the pod is refused because the
// native PostgreSQL database carries extensions only a superuser can create.
const untrustedPostgresExtensions: AppError = {
  kind: "untrustedPostgresExtensions",
  message: "unused: the arm translates its own key",
  args: { name: "shop", extensions: "adminpack, pg_stat_statements" },
};

describe("getErrorMessage on a copy refused over PostgreSQL extensions", () => {
  afterEach(async () => {
    await i18n.changeLanguage("en");
  });

  test("names the project and each extension, and says what to do", () => {
    expect(getErrorMessage(untrustedPostgresExtensions, "fallback")).toBe(
      "The data of shop was not copied: its native database uses extensions only a superuser can create, adminpack, pg_stat_statements. Drop them from the native database, then relaunch the app or switch the project again",
    );
  });

  test("says it in French too", async () => {
    const english = getErrorMessage(untrustedPostgresExtensions, "fallback");
    await i18n.changeLanguage("fr");

    const message = getErrorMessage(untrustedPostgresExtensions, "fallback");

    expect(message).toContain("shop");
    expect(message).toContain("adminpack, pg_stat_statements");
    expect(message).not.toContain("{{");
    expect(message).not.toBe(english);
  });
});

// What the backend serializes under Windows when System, PID 4, holds a
// port while a program known to serve through HTTP.sys runs, as IIS holds
// port 80 on the windows-2025 runner, and while none of them runs.
const heldForIis: AppError = {
  kind: "portHeldBySystemWithHttpSysClients",
  message:
    "Port {{port}} is held by Windows itself, the System process. Most often that is HTTP.sys, the HTTP server of Windows, listening for another program; of the programs known to serve through it, this computer runs {{programs}}. `netsh http show servicestate view=requestq` lists the address each program registered with it",
  args: { port: 80, programs: "IIS" },
};

const heldForAnother: AppError = {
  kind: "portHeldBySystem",
  message:
    "Port {{port}} is held by Windows itself, the System process. Most often that is HTTP.sys, the HTTP server of Windows, listening for another program. `netsh http show servicestate view=requestq` lists the address each program registered with it",
  args: { port: 80 },
};

describe("getErrorMessage on a port System holds under Windows", () => {
  afterEach(async () => {
    await i18n.changeLanguage("en");
  });

  test("names the running HTTP.sys programs as what runs, never as the holder", () => {
    const message = getErrorMessage(heldForIis, "fallback");
    expect(message).toBe(
      "Port 80 is held by Windows itself, the System process. Most often that is HTTP.sys, the HTTP server of Windows, listening for another program; of the programs known to serve through it, this computer runs IIS. `netsh http show servicestate view=requestq` lists the address each program registered with it",
    );
    expect(message).not.toContain("PID 4");
  });

  test("gives the command that lists the registrations, whatever runs", () => {
    expect(getErrorMessage(heldForAnother, "fallback")).toContain(
      "`netsh http show servicestate view=requestq`",
    );
    expect(getErrorMessage(heldForIis, "fallback")).toContain(
      "`netsh http show servicestate view=requestq`",
    );
  });

  test("says both in French too, the command untranslated", async () => {
    await i18n.changeLanguage("fr");
    const iis = getErrorMessage(heldForIis, "fallback");
    expect(iis).toContain("80");
    expect(iis).toContain("IIS");
    expect(iis).toContain("`netsh http show servicestate view=requestq`");
    expect(iis).not.toContain("is held by");
    expect(iis).not.toContain("{{");
    const another = getErrorMessage(heldForAnother, "fallback");
    expect(another).toContain("`netsh http show servicestate view=requestq`");
    expect(another).not.toContain("is held by");
    expect(another).not.toContain("{{");
  });
});

describe("formatCalendarDay", () => {
  const zone = process.env.TZ;

  afterEach(() => {
    process.env.TZ = zone;
  });

  test.each(["UTC", "America/Los_Angeles", "Pacific/Kiritimati"])(
    "keeps the published day in %s",
    (timeZone) => {
      // Parsed as an ISO string, the day would be UTC midnight, which a zone
      // behind UTC shows as the day before.
      process.env.TZ = timeZone;
      expect(formatCalendarDay("2025-11-12", "en-US")).toBe("Nov 12, 2025");
    },
  );

  test("follows the locale it is given", () => {
    expect(formatCalendarDay("2027-11-11", "fr-FR")).toBe("11 nov. 2027");
  });
});

// What the backend serializes when the FrankenPHP of a PHP version cannot be
// installed on demand (issue #485).
const frankenphpDownloadFailed: AppError = {
  kind: "frankenphpDownloadFailed",
  message: "The FrankenPHP of PHP {{version}} could not be downloaded: {{detail}}",
  args: { version: "8.5", detail: "HTTP 503 for https://binaries.fadogen.app/frankenphp.tar.gz" },
};

const frankenphpDigestMismatch: AppError = {
  kind: "frankenphpDigestMismatch",
  message:
    "The FrankenPHP downloaded for PHP {{version}} does not match the digest of its catalogue, so it was not installed",
  args: { version: "8.5" },
};

describe("getErrorMessage on the FrankenPHP of a PHP version", () => {
  afterEach(async () => {
    await i18n.changeLanguage("en");
  });

  test("names the version and what failed", () => {
    expect(getErrorMessage(frankenphpDownloadFailed, "fallback")).toBe(
      "The FrankenPHP of PHP 8.5 could not be downloaded: HTTP 503 for https://binaries.fadogen.app/frankenphp.tar.gz",
    );
    expect(getErrorMessage(frankenphpDigestMismatch, "fallback")).toBe(
      "The FrankenPHP downloaded for PHP 8.5 does not match the digest of its catalogue, so it was not installed",
    );
  });

  test("translates each failure in French", async () => {
    await i18n.changeLanguage("fr");
    for (const error of [frankenphpDownloadFailed, frankenphpDigestMismatch]) {
      const message = getErrorMessage(error, "fallback");
      expect(message).toContain("FrankenPHP");
      expect(message).not.toContain("{{");
      expect(message).not.toBe(error.message);
    }
    expect(getErrorMessage(frankenphpDownloadFailed, "fallback")).toContain("PHP 8.5");
    expect(getErrorMessage(frankenphpDigestMismatch, "fallback")).toContain("PHP 8.5");
  });
});

// What the backend serializes when a project's native Octane server cannot
// run (issue #486).
const octaneCaddyfileUnusable: AppError = {
  kind: "octaneCaddyfileUnusable",
  message:
    "The Caddyfile of Octane at {{path}} has no {$CADDY_GLOBAL_OPTIONS} line or no frankenphp block, so its server cannot be kept on the loopback",
  args: { path: "/work/shop/vendor/laravel/octane/src/Commands/stubs/Caddyfile" },
};

const nativeOctaneFailed: AppError = {
  kind: "nativeOctaneFailed",
  message: "The Octane server of {{name}} did not start: {{detail}}",
  args: { name: "shop", detail: "exited with status 1" },
};

describe("getErrorMessage on a native Octane server", () => {
  afterEach(async () => {
    await i18n.changeLanguage("en");
  });

  test("names the stub or the project and what failed", () => {
    expect(getErrorMessage(octaneCaddyfileUnusable, "fallback")).toBe(
      "The Caddyfile of Octane at /work/shop/vendor/laravel/octane/src/Commands/stubs/Caddyfile has no {$CADDY_GLOBAL_OPTIONS} line or no frankenphp block, so its server cannot be kept on the loopback",
    );
    expect(getErrorMessage(nativeOctaneFailed, "fallback")).toBe(
      "The Octane server of shop did not start: exited with status 1",
    );
  });

  test("translates each failure in French", async () => {
    await i18n.changeLanguage("fr");
    expect(getErrorMessage(octaneCaddyfileUnusable, "fallback")).toContain(
      "/work/shop/vendor/laravel/octane/src/Commands/stubs/Caddyfile",
    );
    expect(getErrorMessage(nativeOctaneFailed, "fallback")).toBe(
      "Le serveur Octane de shop n'a pas démarré : exited with status 1",
    );
    for (const error of [octaneCaddyfileUnusable, nativeOctaneFailed]) {
      const message = getErrorMessage(error, "fallback");
      expect(message).not.toContain("{{");
      expect(message).not.toBe(error.message);
    }
  });
});

describe("managed port conflicts", () => {
  afterEach(async () => {
    await i18n.changeLanguage("en");
  });

  test("shows the command for a versioned Homebrew service in French", async () => {
    await i18n.changeLanguage("fr");
    const error: AppError = {
      kind: "portManaged",
      message: "",
      args: {
        port: 3306,
        processInfo: "mysqld (PID 812)",
        service: "Homebrew",
        command: "brew services stop mysql@8.4",
      },
    };
    expect(getErrorMessage(error, "fallback")).toBe(
      "Le port 3306 est déjà utilisé par mysqld (PID 812). Pour arrêter le service Homebrew et désactiver son démarrage automatique, exécutez `brew services stop mysql@8.4`.",
    );
  });

  test("distinguishes finding the container from stopping it", () => {
    const error: AppError = {
      kind: "portPublished",
      message: "",
      args: {
        port: 8080,
        processInfo: "com.docker.backend (PID 812)",
        service: "Docker Desktop",
        command:
          'docker ps -q | while read -r id; do if docker port "$id" | grep -Eq \'/tcp -> .*:8080$\'; then echo "$id"; fi; done',
      },
    };
    expect(getErrorMessage(error, "fallback")).toContain(
      'Use `docker ps -q | while read -r id; do if docker port "$id" | grep -Eq \'/tcp -> .*:8080$\'; then echo "$id"; fi; done` to find the container and stop it, or quit Docker Desktop.',
    );
  });
});

describe("getErrorMessage on a Rust toolchain that cannot build the project", () => {
  afterEach(async () => {
    await i18n.changeLanguage("en");
  });

  const refusals: AppError[] = [
    { kind: "rustMissingXcodeTools", message: "untranslated", args: {} },
    { kind: "rustMissingCc", message: "untranslated", args: {} },
    { kind: "rustMissingMsvc", message: "untranslated", args: {} },
    { kind: "rustOutdated", message: "untranslated", args: { minimum: "1.99" } },
    { kind: "rustSelectionRequired", message: "untranslated", args: { minimum: "1.99" } },
  ];

  test.each(refusals)("says what to do in both languages for $kind", async (refusal) => {
    const english = getErrorMessage(refusal, "fallback");
    await i18n.changeLanguage("fr");
    const french = getErrorMessage(refusal, "fallback");

    for (const message of [english, french]) {
      expect(message).not.toBe("untranslated");
      expect(message).not.toContain("{{");
      if (refusal.args.minimum) expect(message).toContain("1.99");
    }
    expect(french).not.toBe(english);
  });
});
