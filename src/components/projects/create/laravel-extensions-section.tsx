import { useStore } from "@tanstack/react-form";
import { useTranslation } from "react-i18next";
import { FormSection } from "@/components/composed/form-section";
import { withForm } from "@/hooks/form";
import { useNativeBuilds } from "@/hooks/queries/use-mode";
import { nativeBuildWarning } from "@/lib/native-builds";
import { isWindows } from "@/lib/platform";
import {
  canQueueSearch,
  choices,
  driverFields,
  needsRedis,
} from "@/lib/schemas/laravel-extensions";
import {
  databaseOptions,
  modeOptions,
  projectFormOpts,
  laravelFeatureDefs,
} from "@/lib/schemas/project-creation";

export const LaravelExtensionsSection = withForm({
  ...projectFormOpts,
  render: function Render({ form }) {
    const { t } = useTranslation();
    const builds = useNativeBuilds();
    const php = useStore(form.store, (s) => s.values.framework === "laravel");
    const extra = useStore(form.store, (s) => s.values.extra);
    const allowPod = useStore(form.store, (s) => s.values.cliDatabase !== "sqlsrv") && php;
    const mode = allowPod ? extra.mode : "native";
    const supportsOctane = useStore(form.store, (s) => s.values.phpVersion !== "8.2") && php;
    const features = laravelFeatureDefs(t);
    const labels = {
      logChannel: t("Log channel"),
      cacheStore: t("Cache"),
      sessionDriver: t("Sessions"),
      queueConnection: t("Queue"),
      broadcast: t("Broadcasting"),
      search: t("Search engine"),
      disk: t("File storage"),
      mailer: t("Mail transport"),
    };
    const names: Record<string, string> = {
      default: t("CLI default"),
      database: t("Database"),
      redis: "Redis",
      octane: "Octane",
      sqs: "Amazon SQS",
      cloud: "Laravel Cloud",
      smtp: "Mailpit SMTP",
      ses: "Amazon SES",
      postmark: "Postmark",
      resend: "Resend",
      reverb: "Reverb",
      typesense: "Typesense",
      meilisearch: "Meilisearch",
      turbopuffer: "Turbopuffer",
      algolia: "Algolia",
      garage: "Garage S3",
      s3: t("External S3"),
    };
    return (
      <FormSection title={t("Optional Features")}>
        <form.AppField
          name="extra.enabled"
          children={(field) => (
            <field.FeatureCardField
              label={t("Configure services with Fadogen")}
              description={t(
                "Apply these settings after Laravel CLI finishes. External providers require your own credentials.",
              )}
            />
          )}
        />
        {extra.enabled && (
          <>
            {allowPod && (
              <form.AppField
                name="extra.mode"
                children={(field) => (
                  <field.OptionCardGroupField
                    label={t("Execution mode")}
                    options={modeOptions(t)}
                    columns={2}
                  />
                )}
              />
            )}
            {!php && (
              <form.AppField
                name="extra.database"
                children={(field) => (
                  <field.OptionCardGroupField
                    label={t("Database")}
                    options={databaseOptions()}
                    columns={2}
                  />
                )}
              />
            )}
            {!php && (
              <form.AppField
                name="extra.runtime"
                children={(field) => (
                  <field.OptionCardGroupField
                    label={t("Execution mode")}
                    columns={3}
                    options={[
                      {
                        value: "watch",
                        label: t("Live reload"),
                        description: t("Restart the Laravel server when source files change"),
                      },
                      {
                        value: "direct",
                        label: t("Direct"),
                        description: t("Run the Laravel server without a file watcher"),
                      },
                      {
                        value: "release",
                        label: t("Optimized"),
                        description: t("Run the optimized build without a file watcher"),
                      },
                    ]}
                  />
                )}
              />
            )}
            {supportsOctane && (
              <form.AppField
                name="extra.octane"
                listeners={{
                  onChange: ({ value }) => {
                    if (!value && extra.cacheStore === "octane")
                      form.setFieldValue("extra.cacheStore", "default");
                  },
                }}
                children={(field) => <field.FeatureCardField {...features.octane} />}
              />
            )}
            {driverFields.map((key) => (
              <form.AppField
                key={key}
                name={`extra.${key}`}
                children={(field) => (
                  <field.OptionCardGroupField
                    label={labels[key]}
                    columns={3}
                    options={choices(key, php, supportsOctane && extra.octane).map((value) => ({
                      value,
                      label: names[value] ?? value,
                      warning:
                        value === "garage" || value === "typesense"
                          ? nativeBuildWarning(t, builds, value, mode)
                          : undefined,
                    }))}
                  />
                )}
              />
            ))}
            {!php && (
              <form.AppField
                name="extra.sms"
                children={(field) => (
                  <field.OptionCardGroupField
                    label="SMS"
                    columns={3}
                    options={[
                      { value: "default", label: t("CLI default") },
                      { value: "log", label: "log" },
                      { value: "telnyx", label: "Telnyx" },
                    ]}
                  />
                )}
              />
            )}
            <form.AppField
              name="extra.encryptSessions"
              children={(field) => (
                <field.FeatureCardField
                  label={t("Encrypt sessions")}
                  description="SESSION_ENCRYPT=true"
                />
              )}
            />
            {canQueueSearch(extra.search, extra.queueConnection) && (
              <form.AppField
                name="extra.queueSearch"
                children={(field) => (
                  <field.FeatureCardField
                    label={t("Queue search indexing")}
                    description={php ? "SCOUT_QUEUE=true" : "SEARCH_QUEUE=true"}
                  />
                )}
              />
            )}
            {needsRedis(extra) && (
              <form.AppField
                name="extra.valkey"
                children={(field) => (
                  <field.FeatureCardField
                    label="Valkey"
                    description={t("Use Valkey for all Redis connections")}
                    warning={nativeBuildWarning(t, builds, "valkey", mode)}
                  />
                )}
              />
            )}
            {php && extra.queueConnection === "redis" && (
              <form.AppField
                name="extra.horizon"
                children={(field) => (
                  <field.FeatureCardField
                    label="Horizon"
                    description={t("Dashboard for Redis queues")}
                    warning={
                      mode === "native" && isWindows()
                        ? t("{{service}} is not available in native mode on Windows.", {
                            service: "Horizon",
                          })
                        : undefined
                    }
                  />
                )}
              />
            )}
            <form.AppField
              name="extra.scheduler"
              children={(field) => <field.FeatureCardField {...features.taskScheduler} />}
            />
            {!php && (
              <form.AppField
                name="extra.ssr"
                children={(field) => (
                  <field.FeatureCardField
                    label="Inertia SSR"
                    description={t("Build the server-rendered frontend for deployment")}
                  />
                )}
              />
            )}
          </>
        )}
      </FormSection>
    );
  },
});
