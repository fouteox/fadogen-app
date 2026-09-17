import type { TFunction } from "i18next";
import type { DataCopyPhase } from "@/bindings";

/**
 * What the project's data is doing at its switch, one sentence per phase
 * (ADR 0025). A logical dump does not announce its size, so this is what
 * replaces a percentage.
 */
export function dataCopyPhaseLabel(t: TFunction, phase: DataCopyPhase): string {
  switch (phase) {
    case "savingTarget":
      return t("Saving the database this project is moving to…");
    case "copying":
      return t("Copying the project's data…");
    case "restoringTarget":
      return t("The copy failed: putting the database back as it was…");
  }
}
