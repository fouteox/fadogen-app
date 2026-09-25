import type { TFunction } from "i18next";
import type { NativeBuilds } from "@/bindings";
import { serviceLabel, sharedServiceLabel } from "@/lib/native-plan";
import { DEV_MODE, type DevMode } from "@/types";

/** A service the current platform's metadata may serve no native build of. */
export type NativeBuildService = keyof NativeBuilds;

function label(service: NativeBuildService): string {
  return service === "valkey" ? serviceLabel(service) : sharedServiceLabel(service);
}

/**
 * What a creation form says on the card of a service this platform has no
 * native build of, from the facts the plan of a way back warns from, never
 * from the platform's name (ADR 0025). A native project reads the bare
 * fact; a container project reads what its way back will cost. The cache
 * sentence names no engine: which one the project lands on is the plan's
 * to say, from the majors the metadata serves that day.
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
  const name = label(service);
  if (mode === DEV_MODE.NATIVE) {
    return t("{{service}} has no native build on this system.", { service: name });
  }
  return service === "valkey"
    ? t(
        "{{service}} has no native build on this system: the keys of its cache stay in the pod when the project comes back native.",
        { service: name },
      )
    : t(
        "{{service}} has no native build on this system: it runs in the project's pod and does not come back.",
        { service: name },
      );
}

/** A shared service whose page reads whether this platform serves it. */
export type SharedNativeBuild = Exclude<NativeBuildService, "valkey">;

/**
 * Where the page of a shared service says it runs: natively where this
 * platform serves its build, in the pod of each Container-mode project that
 * uses it where none is served (ADR 0025).
 *
 * Facts not read yet, or that could not be read, are an open question, and
 * the page concludes nothing from one.
 */
export type ServiceHost = "native" | "pod" | "unread";

export function nativeServiceHost(
  builds: NativeBuilds | undefined,
  service: SharedNativeBuild,
): ServiceHost {
  if (builds === undefined) return "unread";
  return builds[service] ? "native" : "pod";
}
