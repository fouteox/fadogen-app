import i18n from "i18next";
import { clsx, type ClassValue } from "clsx";
import { twMerge } from "tailwind-merge";
import { isAppError } from "@/types";

export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs));
}

/**
 * Translates a structured AppError from the backend using i18n.
 * Uses convention: error kind "portInUse" → i18n key "error.portInUse"
 * Falls back to extracting message from Error objects or the provided fallback.
 */
export function getErrorMessage(error: unknown, fallback: string): string {
  if (isAppError(error)) {
    return i18n.t(`error.${error.kind}`, (error.args as Record<string, unknown>) ?? {});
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
