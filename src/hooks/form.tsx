import { useCallback, useId } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { createFormHookContexts, createFormHook } from "@tanstack/react-form";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Field, FieldDescription, FieldError, FieldLabel } from "@/components/ui/field";
import {
  OptionCardGroupFromOptions,
  type OptionCardOption,
} from "@/components/composed/option-card";
import { FeatureCard } from "@/components/composed/feature-card";

export type ErrorTranslator = (
  errors: Array<{ message?: string } | undefined>,
) => Array<{ message?: string } | undefined>;

function translateErrorCode(t: TFunction, code: string): string | undefined {
  switch (code) {
    case "required":
      return t("This field is required.");
    case "invalid_email":
      return t("Please enter a valid email address.");
    case "customRepoRequired":
      return t("Repository is required for custom starter kit.");
    case "projectNameTaken":
      return t("A project with this name already exists in the selected directory.");
    case "sshPortRange":
      return t("Enter a port number between 1 and 65535.");
    case "phpLimitRange":
      return t("Value must be between 1 and 8192 MB");
    default:
      return undefined;
  }
}

export function useErrorTranslator(): ErrorTranslator {
  const { t } = useTranslation();
  return useCallback(
    (errors: Array<{ message?: string } | undefined>) =>
      errors.map((err) => {
        if (!err?.message) return err;
        const translated = translateErrorCode(t, err.message);
        return translated ? { ...err, message: translated } : err;
      }),
    [t],
  );
}

export const { fieldContext, formContext, useFieldContext, useFormContext } =
  createFormHookContexts();

function SelectField({
  label,
  options,
  placeholder,
  translateErrors,
}: {
  label: string;
  options: { value: string; label: string }[];
  placeholder?: string;
  translateErrors?: ErrorTranslator;
}): React.ReactElement {
  const field = useFieldContext<string>();
  const errorId = useId();
  const isInvalid = field.state.meta.isTouched && !field.state.meta.isValid;
  const errors = translateErrors
    ? translateErrors(field.state.meta.errors)
    : field.state.meta.errors;
  return (
    <Field data-invalid={isInvalid || undefined}>
      <FieldLabel htmlFor={field.name}>{label}</FieldLabel>
      <Select
        name={field.name}
        value={field.state.value}
        onValueChange={(v) => v && field.handleChange(v)}
        items={options}
      >
        <SelectTrigger
          id={field.name}
          aria-invalid={isInvalid}
          aria-describedby={isInvalid ? errorId : undefined}
        >
          <SelectValue placeholder={placeholder} />
        </SelectTrigger>
        <SelectContent>
          {options.map((opt) => (
            <SelectItem key={opt.value} value={opt.value}>
              {opt.label}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
      {isInvalid && <FieldError id={errorId} errors={errors} />}
    </Field>
  );
}

function SwitchField({
  label,
  description,
}: {
  label: string;
  description?: string;
}): React.ReactElement {
  const field = useFieldContext<boolean>();
  const descriptionId = useId();
  return (
    <Field orientation="horizontal">
      <FieldLabel htmlFor={field.name}>{label}</FieldLabel>
      {description && <FieldDescription id={descriptionId}>{description}</FieldDescription>}
      <Switch
        aria-describedby={description ? descriptionId : undefined}
        id={field.name}
        name={field.name}
        checked={field.state.value}
        onCheckedChange={field.handleChange}
      />
    </Field>
  );
}

function TextField({
  label,
  placeholder,
  type,
  min,
  max,
  translateErrors,
}: {
  label: string;
  placeholder?: string;
  type?: "text" | "password" | "email" | "number";
  min?: number;
  max?: number;
  translateErrors?: ErrorTranslator;
}): React.ReactElement {
  const field = useFieldContext<string>();
  const errorId = useId();
  const isInvalid = field.state.meta.isTouched && !field.state.meta.isValid;
  const errors = translateErrors
    ? translateErrors(field.state.meta.errors)
    : field.state.meta.errors;
  return (
    <Field data-invalid={isInvalid || undefined}>
      <FieldLabel htmlFor={field.name}>{label}</FieldLabel>
      <Input
        id={field.name}
        name={field.name}
        type={type}
        min={min}
        max={max}
        value={field.state.value}
        onChange={(e) => field.handleChange(e.target.value)}
        onBlur={field.handleBlur}
        aria-invalid={isInvalid}
        aria-describedby={isInvalid ? errorId : undefined}
        placeholder={placeholder}
      />
      {isInvalid && <FieldError id={errorId} errors={errors} />}
    </Field>
  );
}

function OptionCardGroupField({
  label,
  options,
  columns,
}: {
  label: string;
  options: OptionCardOption[];
  columns?: 2 | 3 | 4;
}): React.ReactElement {
  const field = useFieldContext<string>();
  return (
    <OptionCardGroupFromOptions
      label={label}
      options={options}
      columns={columns}
      value={field.state.value}
      onChange={field.handleChange}
      name={field.name}
    />
  );
}

function FeatureCardField({
  label,
  description,
  warning,
  docUrl,
}: {
  label: string;
  description?: string;
  warning?: string;
  docUrl?: string;
}): React.ReactElement {
  const field = useFieldContext<boolean>();
  return (
    <FeatureCard
      label={label}
      description={description}
      warning={warning}
      docUrl={docUrl}
      checked={field.state.value}
      onCheckedChange={field.handleChange}
    />
  );
}

function DialogActions({
  submitDisabled = false,
  onCancel,
  label,
  loadingLabel,
}: {
  submitDisabled?: boolean;
  onCancel: () => void;
  label: string;
  loadingLabel: string;
}): React.ReactElement {
  const form = useFormContext();
  const { t } = useTranslation();
  return (
    <form.Subscribe
      selector={(s: { canSubmit: boolean; isSubmitting: boolean }): [boolean, boolean] => [
        s.canSubmit,
        s.isSubmitting,
      ]}
      children={([canSubmit, isSubmitting]: [boolean, boolean]) => (
        <>
          <Button type="button" variant="outline" onClick={onCancel} disabled={isSubmitting}>
            {t("Cancel")}
          </Button>
          <Button type="submit" disabled={submitDisabled || !canSubmit || isSubmitting}>
            {isSubmitting ? loadingLabel : label}
          </Button>
        </>
      )}
    />
  );
}

export const { useAppForm, withForm, withFieldGroup } = createFormHook({
  fieldComponents: { SelectField, SwitchField, TextField, OptionCardGroupField, FeatureCardField },
  formComponents: { DialogActions },
  fieldContext,
  formContext,
});
