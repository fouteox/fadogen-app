import { useTranslation } from "react-i18next";
import { withForm } from "@/hooks/form";
import { SectionHeading } from "@/components/composed/section-heading";
import {
  Field,
  FieldDescription,
  FieldError,
  FieldLabel,
} from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { sanitizeProjectName } from "@/lib/sanitize-project-name";
import {
  projectFormOpts,
  useProjectErrorTranslator,
  FRAMEWORK_OPTIONS,
  DATABASE_OPTIONS,
} from "@/lib/schemas/project-creation";
import type { PhpVersion, WatchedDirectory } from "@/types";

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
      label: d.path.split("/").pop() ?? d.path,
    }));

    const phpVersionOptions = phpVersions.map((v) => ({
      value: v.version,
      label: v.version,
    }));

    return (
      <section>
        <SectionHeading>{t("General")}</SectionHeading>
        <div className="space-y-4">
          <form.AppField
            name="framework"
            children={(field) => (
              <field.SelectField
                label={t("Framework")}
                options={FRAMEWORK_OPTIONS}
              />
            )}
          />

          <form.AppField
            name="directory"
            children={(field) => (
              <field.SelectField
                label={t("Directory")}
                options={directoryOptions}
                placeholder={t("Select a directory")}
                translateErrors={translateErrors}
              />
            )}
          />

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
                    <FieldError errors={translateErrors(field.state.meta.errors)} />
                  )}
                </Field>
              );
            }}
          />

          <form.AppField
            name="phpVersion"
            children={(field) => (
              <field.SelectField
                label={t("PHP Version")}
                options={phpVersionOptions}
                translateErrors={translateErrors}
              />
            )}
          />

          <form.AppField
            name="database"
            children={(field) => (
              <field.SelectField
                label={t("Database")}
                options={DATABASE_OPTIONS}
              />
            )}
          />
        </div>
      </section>
    );
  },
});
