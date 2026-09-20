import type { TFunction } from "i18next";
import type { NativeBuilds } from "@/bindings";
import { DEV_MODE, type DevMode } from "@/types";

/** A service the current platform's metadata may serve no native build of. */
export type NativeBuildService = keyof NativeBuilds;

/** Product names, never translated. */
const LABELS: Record<NativeBuildService, string> = {
  valkey: "Valkey",
  typesense: "Typesense",
  garage: "Garage",
};

/**
 * What a creation form says on the card of a service this platform has no
 * native build of, from the facts the plan of a way back warns from, never
 * from the platform's name (ADR 0025). A native project reads the bare
 * fact; a container project reads what its way back will say.
 *
 * Facts not read yet, or that could not be read, are an open question, and
 * an open question is not a warning.
 */
export function nativeBuildWarning(
  t: TFunction,
  builds: NativeBuilds | undefined,
  service: NativeBuildService,
  mode: DevMode,
): string | undefined {
  if (builds === undefined || builds[service]) return undefined;
  const label = LABELS[service];
  if (mode === DEV_MODE.NATIVE) {
    return t("{{service}} has no native build on this system.", { service: label });
  }
  return service === "valkey"
    ? t(
        "{{service}} has no native build on this system: the project comes back native on Redis, and the keys of its cache stay in the pod.",
        { service: label },
      )
    : t(
        "{{service}} has no native build on this system: it runs in the project's pod and does not come back.",
        { service: label },
      );
}
