import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { withForm } from "@/hooks/form";
import { FormSection } from "@/components/composed/form-section";
import {
  Field,
  FieldError,
  FieldLabel,
} from "@/components/ui/field";
import {
  InputGroup,
  InputGroupAddon,
  InputGroupInput,
} from "@/components/ui/input-group";
import { Spinner } from "@/components/ui/spinner";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { SelectWrapItem } from "@/components/composed/select-wrap-item";
import {
  LaravelIcon,
  SymfonyIcon,
  SQLiteIcon,
  MySQLIcon,
  MariaDBIcon,
  PostgreSQLIcon,
} from "@/components/icons";
import { sanitizeProjectName } from "@/lib/sanitize-project-name";
import { checkProjectNameAvailable } from "@/lib/api";
import { useErrorTranslator } from "@/hooks/form";
import {
  projectFormOpts,
  frameworkOptions,
  databaseOptions,
} from "@/lib/schemas/project-creation";
import type { PhpVersion, WatchedDirectory } from "@/types";

const FRAMEWORK_ICONS: Record<string, React.ReactNode> = {
  laravel: <LaravelIcon className="size-5" />,
  symfony: <SymfonyIcon className="size-5" />,
};

const DATABASE_ICONS: Record<string, React.ReactNode> = {
  sqlite: <SQLiteIcon className="size-5" />,
  mysql: <MySQLIcon className="size-5" />,
  mariadb: <MariaDBIcon className="size-5" />,
  postgresql: <PostgreSQLIcon className="size-5" />,
};

type FieldWithValidationState = {
  state: { meta: { isTouched: boolean; isValidating: boolean; isValid: boolean } };
};

function isFieldInvalid(field: FieldWithValidationState): boolean {
  return field.state.meta.isTouched && !field.state.meta.isValidating && !field.state.meta.isValid;
}

export const GeneralSection = withForm({
  ...projectFormOpts,
  props: {
    directories: [] as WatchedDirectory[],
    phpVersions: [] as PhpVersion[],
  },
  render: function Render({ form, directories, phpVersions }) {
    const { t } = useTranslation();
    const translateErrors = useErrorTranslator();

    const directoryOptions = useMemo(
      () => directories.map((d) => ({ value: d.id, label: d.path })),
      [directories],
    );

    const phpVersionOptions = useMemo(
      () => phpVersions.map((v) => ({ value: v.version, label: v.version })),
      [phpVersions],
    );

    const fwOptions = useMemo(
      () =>
        frameworkOptions().map((opt) => ({
          ...opt,
          icon: FRAMEWORK_ICONS[opt.value],
        })),
      [],
    );

    const dbOptions = useMemo(
      () =>
        databaseOptions().map((opt) => ({
          ...opt,
          icon: DATABASE_ICONS[opt.value],
        })),
      [],
    );

    return (
      <FormSection title={t("Project Setup")}>
          <form.AppField
            name="framework"
            children={(field) => (
              <field.OptionCardGroupField
                label={t("Framework")}
                options={fwOptions}
                columns={2}
              />
            )}
          />

          <form.Field
            name="directory"
            children={(dirField) => (
              <form.Field
                name="projectName"
                asyncDebounceMs={300}
                validators={{
                  onChangeListenTo: ["directory"],
                  onChangeAsync: async ({ value, fieldApi }) => {
                    const directory = fieldApi.form.getFieldValue("directory");
                    if (!directory || !value) return undefined;
                    const available = await checkProjectNameAvailable(directory, value);
                    return available ? undefined : { message: "projectNameTaken" };
                  },
                }}
                children={(nameField) => {
                  const dirInvalid = isFieldInvalid(dirField);
                  const nameInvalid = isFieldInvalid(nameField);
                  const nameValidating = nameField.state.meta.isValidating;
                  return (
                    <div className="grid grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] gap-x-2 gap-y-3 items-end">
                      <Field data-invalid={dirInvalid || undefined}>
                        <FieldLabel htmlFor={dirField.name}>
                          {t("Directory")}
                        </FieldLabel>
                        <Select
                          name={dirField.name}
                          value={dirField.state.value}
                          onValueChange={(v) => v && dirField.handleChange(v)}
                          items={directoryOptions}
                        >
                          <SelectTrigger id={dirField.name} className="w-full" aria-invalid={dirInvalid}>
                            <SelectValue
                              placeholder={t("Select a directory")}
                              className="min-w-0 truncate-start"
                            />
                          </SelectTrigger>
                          <SelectContent>
                            {directoryOptions.map((opt) => (
                              <SelectWrapItem key={opt.value} value={opt.value}>
                                {opt.label}
                              </SelectWrapItem>
                            ))}
                          </SelectContent>
                        </Select>
                      </Field>

                      <span className="leading-9 text-muted-foreground font-mono text-lg">/</span>

                      <Field data-invalid={nameInvalid || undefined}>
                        <FieldLabel htmlFor={nameField.name}>
                          {t("Project Name")}
                        </FieldLabel>
                        <InputGroup>
                          <InputGroupInput
                            id={nameField.name}
                            name={nameField.name}
                            value={nameField.state.value}
                            onChange={(e) =>
                              nameField.handleChange(sanitizeProjectName(e.target.value))
                            }
                            onBlur={nameField.handleBlur}
                            aria-invalid={nameInvalid}
                            placeholder="my-awesome-project"
                          />
                          {nameValidating && dirField.state.value && nameField.state.value && (
                            <InputGroupAddon align="inline-end">
                              <Spinner />
                            </InputGroupAddon>
                          )}
                        </InputGroup>
                      </Field>

                      {(dirInvalid || nameInvalid) && (
                        <>
                          <div>
                            {dirInvalid && (
                              <FieldError
                                errors={translateErrors(dirField.state.meta.errors)}
                              />
                            )}
                          </div>
                          <div />
                          <div>
                            {nameInvalid && (
                              <FieldError
                                errors={translateErrors(nameField.state.meta.errors)}
                              />
                            )}
                          </div>
                        </>
                      )}
                    </div>
                  );
                }}
              />
            )}
          />

          <form.Field
            name="phpVersion"
            children={(field) => {
              const isInvalid = isFieldInvalid(field);
              return (
                <div className="flex items-center gap-3">
                  <FieldLabel htmlFor={field.name}>
                    {t("PHP Version")}
                  </FieldLabel>
                  <Select
                    name={field.name}
                    value={field.state.value}
                    onValueChange={(v) => v && field.handleChange(v)}
                    items={phpVersionOptions}
                  >
                    <SelectTrigger id={field.name}>
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent className="min-w-0">
                      {phpVersionOptions.map((opt) => (
                        <SelectItem key={opt.value} value={opt.value}>
                          {opt.label}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                  {isInvalid && (
                    <FieldError errors={translateErrors(field.state.meta.errors)} />
                  )}
                </div>
              );
            }}
          />

          <form.AppField
            name="database"
            children={(field) => (
              <field.OptionCardGroupField
                label={t("Database")}
                options={dbOptions}
                columns={4}
              />
            )}
          />
      </FormSection>
    );
  },
});
