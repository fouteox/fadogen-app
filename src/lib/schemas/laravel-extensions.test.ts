import type { ServiceType } from "@/bindings";
import { expect, test } from "bun:test";
import { getRequiredServiceTypes } from "@/lib/prerequisites";
import { choices, driverFields, extensionDefaults } from "./laravel-extensions";
import { projectFormOpts, toLaravelCliRequest } from "./project-creation";

const base = { ...projectFormOpts.defaultValues, phpVersion: "8.4", generator: "cli" as const };
const extra = { ...extensionDefaults, enabled: true };

for (const framework of ["laravel", "rust", "go"] as const) {
  const php = framework === "laravel";
  const initial = { ...base, framework };
  test(`${framework} leaves the official installer alone until explicitly enabled`, () => {
    expect(toLaravelCliRequest(initial)).not.toHaveProperty("extensions");
    expect(getRequiredServiceTypes(initial)).toEqual([]);
    const plain = toLaravelCliRequest(initial);
    for (const key of driverFields) {
      for (const driver of choices(key, php, true)) {
        const request = toLaravelCliRequest({
          ...initial,
          extra: { ...extra, [key]: driver, octane: php },
        });
        expect(request).toMatchObject(plain);
        expect(request.extensions?.[key] ?? "default").toBe(driver);
      }
    }
  });
  test(`${framework} selects a single cache service across database, queue, session and cache combinations`, () => {
    for (const database of ["sqlite", "mysql", "mariadb", "postgresql"] as const) {
      for (const cacheStore of choices("cacheStore", php, false)) {
        for (const sessionDriver of choices("sessionDriver", php, false)) {
          for (const queueConnection of choices("queueConnection", php, false)) {
            for (const valkey of [false, true]) {
              const values = {
                ...initial,
                cliDatabase: database === "postgresql" ? ("pgsql" as const) : database,
                extra: { ...extra, database, cacheStore, sessionDriver, queueConnection, valkey },
              };
              const expected: ServiceType[] = database === "sqlite" ? [] : [database];
              if ([queueConnection, sessionDriver, cacheStore].includes("redis"))
                expected.push(valkey ? "valkey" : "redis");
              expect(getRequiredServiceTypes(values)).toEqual(expected);
            }
          }
        }
      }
    }
  });
}
test("stale PHP and compiled settings never leak into a different execution mode", () => {
  const mixed = {
    ...extra,
    mode: "container" as const,
    cacheStore: "octane",
    queueConnection: "cloud",
    disk: "bogus",
    valkey: true,
    horizon: true,
    octane: true,
    ssr: true,
  };
  const php = {
    ...base,
    framework: "laravel" as const,
    cliDatabase: "sqlsrv" as const,
    phpVersion: "8.2",
    extra: mixed,
  };
  expect(toLaravelCliRequest(php).extensions).toMatchObject({
    mode: "native",
    cacheStore: "default",
    queueConnection: "default",
    disk: "default",
    valkey: false,
    horizon: false,
    ssr: false,
    octane: false,
  });
  expect(toLaravelCliRequest({ ...php, framework: "rust" }).extensions).toMatchObject({
    mode: "native",
    cacheStore: "default",
    queueConnection: "cloud",
    ssr: true,
    octane: false,
    horizon: false,
  });
  expect(
    getRequiredServiceTypes({
      ...php,
      cliDatabase: "mysql",
      extra: { ...mixed, queueConnection: "redis" },
    }),
  ).toEqual([]);
});

test("the selected search and queue drivers decide whether queued indexing is available", () => {
  for (const framework of ["laravel", "go", "rust"] as const) {
    const php = framework === "laravel";
    for (const search of choices("search", php, false)) {
      for (const queueConnection of choices("queueConnection", php, false)) {
        const request = toLaravelCliRequest({
          ...base,
          framework,
          extra: {
            ...extra,
            queueConnection,
            search,
            queueSearch: true,
            runtime: "release",
            sms: "telnyx",
          },
        });
        const indexed =
          ["typesense", "meilisearch", "algolia", "turbopuffer"].includes(search) &&
          !["discard", "sync"].includes(queueConnection);
        expect(request.extensions?.queueSearch).toBe(indexed ? true : undefined);
        expect(request.extensions?.runtime).toBe(php ? undefined : "release");
        expect(request.extensions?.sms).toBe(php ? undefined : "telnyx");
      }
    }
  }
});
