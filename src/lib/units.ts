import type { TFunction } from "i18next";
import type { UnitRole } from "@/bindings";

/**
 * What a Unit does for the project that deposited it, as the developer reads
 * it on that project's page (ADR 0013). The role travels with the
 * observation, so the page names each row without re-deriving a Quadlet
 * naming rule of its own.
 */
export function unitRoleLabel(t: TFunction, role: UnitRole): string {
  switch (role) {
    case "pod":
      return t("Pod");
    case "php":
      return t("PHP");
    case "database":
      return t("Database");
    case "cache":
      return t("Cache");
  }
}
