import { useCallback } from "react";
import { useTranslation } from "react-i18next";
import { z } from "zod/v4";
import { formOptions } from "@tanstack/react-form";
import type { TFunction } from "i18next";
import type { ErrorTranslator } from "@/hooks/form";

// --- Enums ---

const teamRoleEnum = z.enum(["admin", "member"]);

// --- Schemas ---

export const teamSchema = z.object({
  name: z.string().min(1, "required"),
  description: z.string(),
});

export const memberSchema = z.object({
  name: z.string().min(1, "required"),
  role: teamRoleEnum,
});

// --- Types ---

export type TeamFormValues = z.infer<typeof teamSchema>;
export type MemberFormValues = z.infer<typeof memberSchema>;

// --- Form options ---

export const teamFormOpts = formOptions({
  defaultValues: { name: "", description: "" } satisfies TeamFormValues,
});

const defaultMemberValues: MemberFormValues = { name: "", role: "member" };

export const memberFormOpts = formOptions({
  defaultValues: defaultMemberValues,
});

// --- Error translation ---

function translateFieldErrors(
  errors: Array<{ message?: string } | undefined>,
  t: TFunction,
): Array<{ message?: string } | undefined> {
  return errors.map((err) => {
    if (!err?.message) return err;
    switch (err.message) {
      case "required":
        return { ...err, message: t("This field is required.") };
      default:
        return err;
    }
  });
}

export function useTeamErrorTranslator(): ErrorTranslator {
  const { t } = useTranslation();
  return useCallback(
    (errors: Array<{ message?: string } | undefined>) =>
      translateFieldErrors(errors, t),
    [t],
  );
}
