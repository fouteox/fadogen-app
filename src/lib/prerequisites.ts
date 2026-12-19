import { laravelExtensions, needsRedis } from "@/lib/schemas/laravel-extensions";
import type { AvailableServiceVersion, DatastoreAction, ServiceType } from "@/bindings";
import type { ServiceVersionInfo } from "@/types";
import {
  usesPhpCli,
  isCompiledLaravel,
  type ProjectCreationFormValues,
} from "@/lib/schemas/project-creation";

// Re-export the backend types used by consumers
export type { DatastoreAction };

// =============================================================================
// Outdated datastore detection
// =============================================================================

export interface OutdatedDatastore {
  serviceType: ServiceType;
  installed: ServiceVersionInfo[];
  latestAvailable: AvailableServiceVersion;
}

/** Determines which datastore service types are required by the form values. */
export function getRequiredServiceTypes(values: ProjectCreationFormValues): ServiceType[] {
  if (usesPhpCli(values) || isCompiledLaravel(values.framework)) {
    const extra = laravelExtensions(values);
    if (!extra || extra.mode === "container") return [];
    const needed: ServiceType[] = [];
    const database = extra.database ?? values.cliDatabase;
    if (database === "mysql" || database === "mariadb") needed.push(database);
    if (database === "postgresql" || database === "pgsql") needed.push("postgresql");
    if (needsRedis(extra)) needed.push(extra.valkey ? "valkey" : "redis");
    return needed;
  }
  if (values.mode === "container") return [];
  const needed: ServiceType[] = [];
  if (values.database === "mysql") needed.push("mysql");
  if (values.database === "mariadb") needed.push("mariadb");
  if (values.database === "postgresql") needed.push("postgresql");
  // Queues are a Laravel feature: the hidden Laravel fields keep their
  // values when the form switches to Symfony, and must not drag an
  // irrelevant Redis/Valkey prerequisite into the Symfony flow.
  if (
    values.framework === "laravel" &&
    values.queueService !== "none" &&
    values.queueBackend !== "database"
  ) {
    needed.push(values.queueBackend as ServiceType);
  }
  return needed;
}

/**
 * Detects outdated datastores among required services.
 * Returns only services where a newer major version is available but not installed.
 * The frontend uses this solely to show the outdated modal, all other prerequisite
 * decisions (missing, stopped, singletons) are handled by the backend.
 */
export function findOutdatedDatastores(
  required: ServiceType[],
  databases: ServiceVersionInfo[],
  caches: ServiceVersionInfo[],
  availableServices: AvailableServiceVersion[],
): OutdatedDatastore[] {
  const allInstalled = [...databases, ...caches];
  const outdated: OutdatedDatastore[] = [];

  for (const type of required) {
    const installed = allInstalled.filter((s) => s.serviceType === type);
    if (installed.length === 0) continue;

    const bestInstalled = [...installed].sort((a, b) =>
      b.major.localeCompare(a.major, undefined, { numeric: true }),
    )[0];
    const highestInstalledMajor = Number(bestInstalled.major);

    const newerAvailable = availableServices
      .filter(
        (s) => s.serviceType === type && !s.isInstalled && Number(s.major) > highestInstalledMajor,
      )
      .sort((a, b) => b.major.localeCompare(a.major, undefined, { numeric: true }));

    if (newerAvailable.length > 0) {
      outdated.push({
        serviceType: type,
        installed,
        latestAvailable: newerAvailable[0],
      });
    }
  }

  return outdated;
}
