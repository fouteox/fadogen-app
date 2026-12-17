import { z } from "zod/v4";
import { formOptions } from "@tanstack/react-form";

// --- Enums ---

const teamRoleEnum = z.enum(["admin", "member"]);

// --- Schemas ---

export const teamSchema = z.object({
  name: z.string().trim().min(1, "required"),
  description: z.string(),
});

export const memberSchema = z.object({
  name: z.string().trim().min(1, "required"),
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
