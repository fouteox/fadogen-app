import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { withForm } from "@/hooks/form";
import { FormSection } from "@/components/composed/form-section";
import {
  Field,
  FieldDescription,
  FieldError,
  FieldLabel,
} from "@/components/ui/field";
import { Input } from "@/components/ui/input";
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
import {
  projectFormOpts,
  useProjectErrorTranslator,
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

export const GeneralSection = withForm({
  ...projectFormOpts,
  props: {
    directories: [] as WatchedDirectory[],
    phpVersions: [] as PhpVersion[],
  },
  render: function Render({ form, directories, phpVersions }) {
    const { t } = useTranslation();
    const translateErrors = useProjectErrorTranslator();

    const directoryOptions = directories.map((d) => ({
      value: d.id,
      label: d.path,
    }));

    const phpVersionOptions = phpVersions.map((v) => ({
      value: v.version,
      label: v.version,
    }));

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

          <div className="grid grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] gap-x-2 gap-y-4 items-end">
            <form.Field
              name="directory"
              children={(field) => {
                const isInvalid =
                  field.state.meta.isTouched && !field.state.meta.isValid;
                return (
                  <Field data-invalid={isInvalid || undefined}>
                    <FieldLabel htmlFor={field.name}>
                      {t("Directory")}
                    </FieldLabel>
                    <Select
                      name={field.name}
                      value={field.state.value}
                      onValueChange={(v) => v && field.handleChange(v)}
                      items={directoryOptions}
                    >
                      <SelectTrigger id={field.name} className="w-full" aria-invalid={isInvalid}>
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
                    {isInvalid && (
                      <FieldError
                        errors={translateErrors(field.state.meta.errors)}
                      />
                    )}
                  </Field>
                );
              }}
            />

            <span className="leading-9 text-muted-foreground font-mono text-lg">/</span>

            <form.Field
              name="projectName"
              children={(field) => {
                const isInvalid =
                  field.state.meta.isTouched && !field.state.meta.isValid;
                return (
                  <Field data-invalid={isInvalid || undefined}>
                    <FieldLabel htmlFor={field.name}>
                      {t("Project Name")}
                    </FieldLabel>
                    <Input
                      id={field.name}
                      name={field.name}
                      value={field.state.value}
                      onChange={(e) =>
                        field.handleChange(sanitizeProjectName(e.target.value))
                      }
                      onBlur={field.handleBlur}
                      aria-invalid={isInvalid}
                      placeholder="my-awesome-project"
                    />
                    {field.state.value && (
                      <FieldDescription>
                        {field.state.value}.localhost
                      </FieldDescription>
                    )}
                    {isInvalid && (
                      <FieldError
                        errors={translateErrors(field.state.meta.errors)}
                      />
                    )}
                  </Field>
                );
              }}
            />
          </div>

          <form.Field
            name="phpVersion"
            children={(field) => {
              const isInvalid =
                field.state.meta.isTouched && !field.state.meta.isValid;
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
