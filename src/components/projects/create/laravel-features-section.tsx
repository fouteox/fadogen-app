import { useCallback, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { withForm } from "@/hooks/form";
import { FormSection } from "@/components/composed/form-section";
import { isWindows } from "@/lib/platform";
import {
  projectFormOpts,
  queueServiceOptions,
  queueBackendOptions,
  availableQueueBackendValues,
  laravelFeatureDefs,
  QueueService,
  QueueBackend,
  showsQueueBackend,
} from "@/lib/schemas/project-creation";

export const LaravelFeaturesSection = withForm({
  ...projectFormOpts,
  render: function Render({ form }) {
    const { t } = useTranslation();

    const windowsWarning = useCallback(
      (service: string): string | undefined =>
        isWindows()
          ? t(
              "{{service}} is not available in native mode on Windows. Use Docker mode for full support.",
              { service },
            )
          : undefined,
      [t],
    );

    const qsOptions = useMemo(
      () =>
        queueServiceOptions(t).map((opt) =>
          opt.value === QueueService.horizon ? { ...opt, warning: windowsWarning("Horizon") } : opt,
        ),
      [t, windowsWarning],
    );
    const features = useMemo(() => laravelFeatureDefs(t), [t]);

    return (
      <FormSection title={t("Optional Features")} className="animate-field-reveal">
        <form.AppField
          name="queueService"
          listeners={{
            // Correct the backend in the change handler (not a post-render
            // effect): if the newly selected service doesn't support the current
            // backend, fall back to a supported default.
            onChange: ({ value }) => {
              if (value === QueueService.none) return;
              const current = form.state.values.queueBackend;
              if (!availableQueueBackendValues(value).includes(current)) {
                form.setFieldValue("queueBackend", QueueBackend.valkey);
              }
            },
          }}
          children={(field) => (
            <field.OptionCardGroupField label={t("Queue")} options={qsOptions} columns={3} />
          )}
        />

        <form.Subscribe
          selector={(s) => s.values.queueService}
          children={(queueService) =>
            showsQueueBackend(queueService) ? (
              <div className="animate-field-reveal">
                <form.AppField
                  name="queueBackend"
                  children={(field) => (
                    <field.OptionCardGroupField
                      label={t("Queue Backend")}
                      options={queueBackendOptions(queueService, t).map((opt) =>
                        opt.value === QueueBackend.valkey
                          ? { ...opt, warning: windowsWarning("Valkey") }
                          : opt,
                      )}
                      columns={3}
                    />
                  )}
                />
              </div>
            ) : null
          }
        />

        <div className="grid auto-rows-[1fr] grid-cols-2 gap-2">
          <form.AppField
            name="taskScheduler"
            children={(field) => <field.FeatureCardField {...features.taskScheduler} />}
          />

          <form.AppField
            name="reverb"
            children={(field) => <field.FeatureCardField {...features.reverb} />}
          />

          <form.AppField
            name="octane"
            children={(field) => <field.FeatureCardField {...features.octane} />}
          />

          <form.AppField
            name="scout"
            children={(field) => (
              <field.FeatureCardField {...features.scout} warning={windowsWarning("Typesense")} />
            )}
          />

          <form.AppField
            name="s3Storage"
            children={(field) => (
              <field.FeatureCardField {...features.s3Storage} warning={windowsWarning("Garage")} />
            )}
          />
        </div>
      </FormSection>
    );
  },
});
