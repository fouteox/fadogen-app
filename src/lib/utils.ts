import i18n from "i18next";
import { clsx, type ClassValue } from "clsx";
import { twMerge } from "tailwind-merge";
import { isAppError } from "@/types";

export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs));
}

/**
 * Extracts a translated message from an unknown error.
 * Automatically translates AppError using the message template from backend.
 */
export function getErrorMessage(error: unknown, fallback: string): string {
  if (isAppError(error)) {
    return i18n.t(error.message, error.args);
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
