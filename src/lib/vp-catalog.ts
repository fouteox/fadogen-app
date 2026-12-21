import type { VpComponent, VpEnvList, VpInstalledVersion } from "@/bindings";
import type { VpEnvListRemote, VpRemoteVersion } from "@/types";

/** Every component `vp env` manages, in display order. */
export const VP_COMPONENTS = [
  "node",
  "npm",
  "pnpm",
  "yarn",
  "bun",
] as const satisfies readonly VpComponent[];

/**
 * The components the JavaScript page lets the user pick. npm stays out: the
 * npm people actually run ships with Node.js, vp never lists that copy, and a
 * managed npm only matters through a project pin, which vp downloads itself.
 */
export const VP_PAGE_COMPONENTS = [
  "node",
  "pnpm",
  "yarn",
  "bun",
] as const satisfies readonly VpComponent[];
export type VpPageComponent = (typeof VP_PAGE_COMPONENTS)[number];

/** Labels as vp itself prints them in `vp env list`. */
export const VP_COMPONENT_LABELS: Record<VpComponent, string> = {
  node: "Node.js",
  npm: "npm",
  pnpm: "pnpm",
  yarn: "Yarn",
  bun: "Bun",
};

/** One row of the JavaScript page: an installed version or an installable major line. */
export interface VpVersionRow {
  version: string;
  isInstalled: boolean;
  /** Explicit global default set through `vp env default`. */
  isDefault: boolean;
  /** LTS codename of the major line; Node.js only. */
  lts: string | null;
  /** Newest version of the same major on the registry when the installed one is older. */
  updateTo: string | null;
}

export type VpCatalog = Record<VpComponent, VpVersionRow[]>;

export function compareVersionsDesc(a: string, b: string): number {
  return b.localeCompare(a, undefined, { numeric: true });
}

function majorOf(version: string): string {
  return version.split(".")[0] ?? version;
}

function versionsOf<T>(
  list: { node: T[]; package_managers: Record<Exclude<VpComponent, "node">, T[]> } | undefined,
  component: VpComponent,
): T[] {
  if (!list) return [];
  return component === "node" ? list.node : list.package_managers[component];
}

/**
 * Merges `vp env list` and `vp env list-remote` into the rows of one
 * component: every installed version, plus the newest registry version of
 * each major line that has nothing installed. An installed version older
 * than the newest of its major gets that version as `updateTo`.
 */
function buildRows(installed: VpInstalledVersion[], remote: VpRemoteVersion[]): VpVersionRow[] {
  const newestByMajor = new Map<string, VpRemoteVersion>();
  for (const candidate of remote) {
    const major = majorOf(candidate.version);
    const newest = newestByMajor.get(major);
    if (!newest || compareVersionsDesc(candidate.version, newest.version) < 0) {
      newestByMajor.set(major, candidate);
    }
  }

  const rows: VpVersionRow[] = installed.map((entry) => {
    const newest = newestByMajor.get(majorOf(entry.version));
    const isNewerAvailable = !!newest && compareVersionsDesc(newest.version, entry.version) < 0;
    return {
      version: entry.version,
      isInstalled: true,
      isDefault: entry.default,
      lts: newest?.lts ?? null,
      updateTo: isNewerAvailable ? newest.version : null,
    };
  });

  const installedMajors = new Set(installed.map((entry) => majorOf(entry.version)));
  for (const [major, newest] of newestByMajor) {
    if (installedMajors.has(major)) continue;
    rows.push({
      version: newest.version,
      isInstalled: false,
      isDefault: false,
      lts: newest.lts,
      updateTo: null,
    });
  }

  return rows.sort((a, b) => compareVersionsDesc(a.version, b.version));
}

export function buildVpCatalog(
  installed: VpEnvList | undefined,
  remote: VpEnvListRemote | undefined,
): VpCatalog {
  const catalog = {} as VpCatalog;
  for (const component of VP_COMPONENTS) {
    catalog[component] = buildRows(versionsOf(installed, component), versionsOf(remote, component));
  }
  return catalog;
}
