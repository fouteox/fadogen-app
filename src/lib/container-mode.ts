import type { TFunction } from "i18next";

/**
 * What the Container mode does not give, said wherever the mode is chosen
 * or read: the pod mounts the project's tree read-write and is no security
 * boundary (ADR 0025).
 */
export function containerModeNote(t: TFunction): string {
  return t("The pod pins versions, it does not isolate the project's code from your machine.");
}
