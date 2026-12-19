import { useTranslation } from "react-i18next";
import { FormSection } from "@/components/composed/form-section";
import { withForm, useErrorTranslator } from "@/hooks/form";
import { projectFormOpts } from "@/lib/schemas/project-creation";

export const LaravelCliSection = withForm({
  ...projectFormOpts,
  render: function Render({ form }) {
    const { t } = useTranslation();
    const translateErrors = useErrorTranslator();
    const automatic = { value: "default", label: t("CLI default") };
    return (
      <FormSection title="Laravel CLI" className="animate-field-reveal">
        <form.AppField
          name="cliDatabase"
          children={(field) => (
            <field.OptionCardGroupField
              label={t("Database")}
              columns={3}
              options={[
                automatic,
                { value: "sqlite", label: "SQLite" },
                { value: "mysql", label: "MySQL" },
                { value: "mariadb", label: "MariaDB" },
                { value: "pgsql", label: "PostgreSQL" },
                { value: "sqlsrv", label: "SQL Server" },
              ]}
            />
          )}
        />
        <form.AppField
          name="cliStarter"
          children={(field) => (
            <field.OptionCardGroupField
              label={t("Starter Kit")}
              columns={3}
              options={[
                { value: "none", label: t("None") },
                { value: "react", label: "React" },
                { value: "vue", label: "Vue" },
                { value: "svelte", label: "Svelte" },
                { value: "livewire", label: "Livewire" },
                { value: "custom", label: t("Custom") },
              ]}
            />
          )}
        />
        <form.Subscribe
          selector={(s) => s.values.cliStarter}
          children={(starter) =>
            starter === "custom" ? (
              <form.AppField
                name="cliPackage"
                children={(field) => (
                  <field.TextField
                    label={t("Composer package")}
                    placeholder="vendor/package"
                    translateErrors={translateErrors}
                  />
                )}
              />
            ) : starter !== "none" ? (
              <>
                <form.AppField
                  name="cliAuthentication"
                  children={(field) => (
                    <field.OptionCardGroupField
                      label={t("Authentication")}
                      columns={3}
                      options={[
                        { value: "native", label: t("Native") },
                        { value: "workos", label: "WorkOS" },
                        { value: "none", label: t("None"), description: "--no-authentication" },
                      ]}
                    />
                  )}
                />
                <form.AppField
                  name="cliTeams"
                  children={(field) => (
                    <field.FeatureCardField label={t("Team support")} description="--teams" />
                  )}
                />
                {starter === "livewire" && (
                  <form.AppField
                    name="cliClassComponents"
                    children={(field) => (
                      <field.FeatureCardField
                        label={t("Livewire class components")}
                        description="--livewire-class-components"
                      />
                    )}
                  />
                )}
              </>
            ) : null
          }
        />
        <form.AppField
          name="cliTesting"
          children={(field) => (
            <field.OptionCardGroupField
              label={t("Testing")}
              columns={3}
              options={[
                automatic,
                { value: "pest", label: "Pest" },
                { value: "phpunit", label: "PHPUnit" },
              ]}
            />
          )}
        />
        <form.AppField
          name="cliNode"
          children={(field) => (
            <field.OptionCardGroupField
              label="Node.js"
              columns={3}
              options={[
                automatic,
                { value: "npm", label: "npm", description: "--npm" },
                { value: "no-node", label: t("Skip"), description: "--no-node" },
              ]}
            />
          )}
        />
        <form.AppField
          name="cliBoost"
          children={(field) => (
            <field.OptionCardGroupField
              label="Laravel Boost"
              columns={3}
              options={[
                automatic,
                { value: "boost", label: t("Install"), description: "--boost" },
                { value: "no-boost", label: t("Skip"), description: "--no-boost" },
              ]}
            />
          )}
        />
        <form.AppField
          name="cliForce"
          children={(field) => (
            <field.FeatureCardField
              label={t("Replace existing directory")}
              description="--force"
              warning={t(
                "The previous directory will be moved to a hidden .fadogen-backup- folder beside the project.",
              )}
            />
          )}
        />
      </FormSection>
    );
  },
});
