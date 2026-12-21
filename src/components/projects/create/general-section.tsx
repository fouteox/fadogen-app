import { extensionDefaults } from "@/lib/schemas/laravel-extensions";
import { useStore } from "@tanstack/react-form";
import { useEffect, useMemo, useState } from "react";
import { FolderCog } from "lucide-react";
import { Link } from "@tanstack/react-router";
import { WatchedDirectoriesDialog } from "@/components/watched-directories-dialog";
import { useTranslation } from "react-i18next";
import { withForm } from "@/hooks/form";
import { FormSection } from "@/components/composed/form-section";
import { Field, FieldError, FieldLabel } from "@/components/ui/field";
import { InputGroup, InputGroupAddon, InputGroupInput } from "@/components/ui/input-group";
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
  RustIcon,
  GoIcon,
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
  usesPhpCli,
  isCompiledLaravel,
  projectFormOpts,
  frameworkOptions,
  databaseOptions,
  modeOptions,
} from "@/lib/schemas/project-creation";
import type { PhpVersion, WatchedDirectory } from "@/types";

const FRAMEWORK_ICONS: Record<string, React.ReactNode> = {
  rust: <RustIcon className="size-5" />,
  go: <GoIcon className="size-5" />,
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
    const [manageDirectories, setManageDirectories] = useState(false);
    const translateErrors = useErrorTranslator();

    const destination = useStore(form.store, (s) =>
      JSON.stringify([
        s.values.directory,
        s.values.projectName,
        s.values.framework,
        s.values.generator,
      ]),
    );
    // A replacement decision applies only to the project the user selected.
    useEffect(() => {
      if (form.getFieldValue("cliForce")) form.setFieldValue("cliForce", false);
    }, [form, destination]);

    // A folder can disappear while the form is open in the directory manager.
    useEffect(() => {
      const current = form.getFieldValue("directory");
      if (current && !directories.some(({ id }) => id === current)) {
        form.setFieldValue("directory", "");
      }
    }, [directories, form]);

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

    const localModeOptions = useMemo(() => modeOptions(t), [t]);

    const dbOptions = useMemo(
      () =>
        databaseOptions().map((opt) => ({
          ...opt,
          icon: DATABASE_ICONS[opt.value],
        })),
      [],
    );

    return (
      <>
        <FormSection title={t("Project Setup")}>
          <form.AppField
            name="framework"
            listeners={{ onChange: () => form.setFieldValue("extra", extensionDefaults) }}
            children={(field) => (
              <field.OptionCardGroupField label={t("Framework")} options={fwOptions} columns={2} />
            )}
          />

          <form.Field
            name="directory"
            children={(dirField) => (
              <form.Field
                name="projectName"
                asyncDebounceMs={300}
                validators={{
                  onChangeListenTo: ["directory", "cliForce"],
                  onChangeAsync: async ({ value, fieldApi }) => {
                    const directory = fieldApi.form.getFieldValue("directory");
                    if (!directory || !value) return undefined;
                    const values = fieldApi.form.state.values;
                    if (usesPhpCli(values) && values.cliForce) return undefined;
                    const available = await checkProjectNameAvailable(directory, value);
                    return available ? undefined : { message: "projectNameTaken" };
                  },
                }}
                children={(nameField) => {
                  const dirInvalid = isFieldInvalid(dirField);
                  const nameInvalid = isFieldInvalid(nameField);
                  const nameValidating = nameField.state.meta.isValidating;
                  return (
                    <div className="grid gap-3 @[30rem]:grid-cols-2">
                      <Field data-invalid={dirInvalid || undefined}>
                        <FieldLabel htmlFor={dirField.name}>{t("Directory")}</FieldLabel>
                        <div className="flex items-center gap-1">
                          {directoryOptions.length === 0 ? (
                            <button
                              id={dirField.name}
                              type="button"
                              aria-label={t("Manage Directories")}
                              className="flex h-9 w-full items-center justify-center gap-2 rounded-md border text-sm hover:bg-muted"
                              aria-invalid={dirInvalid}
                              aria-describedby={dirInvalid ? "directory-error" : undefined}
                              onClick={() => setManageDirectories(true)}
                            >
                              <FolderCog className="size-4" />
                              {t("Manage Directories")}
                            </button>
                          ) : (
                            <>
                              <Select
                                name={dirField.name}
                                value={dirField.state.value}
                                onValueChange={(v) => v && dirField.handleChange(v)}
                                items={directoryOptions}
                              >
                                <SelectTrigger
                                  id={dirField.name}
                                  className="min-w-0 flex-1"
                                  aria-invalid={dirInvalid}
                                  aria-describedby={dirInvalid ? "directory-error" : undefined}
                                >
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
                              <button
                                type="button"
                                className="flex size-9 shrink-0 items-center justify-center rounded-md border hover:bg-muted"
                                title={t("Manage Directories")}
                                aria-label={t("Manage Directories")}
                                onClick={() => setManageDirectories(true)}
                              >
                                <FolderCog className="size-4" />
                              </button>
                            </>
                          )}
                        </div>
                        {dirInvalid && (
                          <FieldError
                            id="directory-error"
                            errors={translateErrors(dirField.state.meta.errors)}
                          />
                        )}
                      </Field>

                      <Field data-invalid={nameInvalid || undefined}>
                        <FieldLabel htmlFor={nameField.name}>{t("Project Name")}</FieldLabel>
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
                            aria-describedby={nameInvalid ? "project-name-error" : undefined}
                            placeholder="my-awesome-project"
                          />
                          {nameValidating && dirField.state.value && nameField.state.value && (
                            <InputGroupAddon align="inline-end">
                              <Spinner />
                            </InputGroupAddon>
                          )}
                        </InputGroup>
                        {nameInvalid && (
                          <FieldError
                            id="project-name-error"
                            errors={translateErrors(nameField.state.meta.errors)}
                          />
                        )}
                      </Field>
                    </div>
                  );
                }}
              />
            )}
          />

          <form.Subscribe
            selector={(s) => [s.values.framework, usesPhpCli(s.values)] as const}
            children={([framework, phpCli]) =>
              isCompiledLaravel(framework) ? (
                <p className="text-muted-foreground text-sm">
                  <code>laravel new &lt;name&gt; --{framework}</code> · <code>laravel dev</code>
                </p>
              ) : (
                <>
                  {framework === "laravel" && (
                    <form.AppField
                      name="generator"
                      children={(field) => (
                        <field.OptionCardGroupField
                          label={t("Project generator")}
                          columns={2}
                          options={[
                            {
                              value: "fadogen",
                              label: "Fadogen",
                              description: "Octane, Horizon, Reverb, Podman",
                            },
                            {
                              value: "cli",
                              label: "Laravel CLI",
                              description: "laravel new --php",
                            },
                          ]}
                        />
                      )}
                    />
                  )}
                  <form.Field
                    name="phpVersion"
                    children={(field) => {
                      const isInvalid = isFieldInvalid(field);
                      return (
                        <div className="flex flex-wrap items-center gap-3">
                          <FieldLabel htmlFor={field.name}>{t("PHP Version")}</FieldLabel>
                          {phpVersionOptions.length === 0 ? (
                            <Link
                              id={field.name}
                              to="/php"
                              aria-invalid={isInvalid}
                              aria-describedby={isInvalid ? "php-version-error" : undefined}
                              className="text-sm underline underline-offset-4"
                            >
                              {t("Install {{name}}", { name: "PHP" })}
                            </Link>
                          ) : (
                            <Select
                              name={field.name}
                              value={field.state.value}
                              onValueChange={(v) => v && field.handleChange(v)}
                              items={phpVersionOptions}
                            >
                              <SelectTrigger
                                id={field.name}
                                aria-invalid={isInvalid}
                                aria-describedby={isInvalid ? "php-version-error" : undefined}
                              >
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
                          )}
                          {isInvalid && (
                            <FieldError
                              id="php-version-error"
                              errors={translateErrors(field.state.meta.errors)}
                            />
                          )}
                        </div>
                      );
                    }}
                  />

                  {!phpCli && (
                    <>
                      <form.AppField
                        name="mode"
                        children={(field) => (
                          <field.OptionCardGroupField
                            label={t("Local mode")}
                            options={localModeOptions}
                            columns={2}
                          />
                        )}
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
                    </>
                  )}
                </>
              )
            }
          />
        </FormSection>
        <WatchedDirectoriesDialog open={manageDirectories} onOpenChange={setManageDirectories} />
      </>
    );
  },
});
