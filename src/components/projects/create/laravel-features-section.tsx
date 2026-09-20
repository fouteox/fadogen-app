import { useCallback, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { useStore } from "@tanstack/react-form";
import { withForm } from "@/hooks/form";
import { FormSection } from "@/components/composed/form-section";
import { useNativeBuilds } from "@/hooks/queries/use-mode";
import { nativeBuildWarning, type NativeBuildService } from "@/lib/native-builds";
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

    const mode = useStore(form.store, (state) => state.values.mode);
    const builds = useNativeBuilds();
    // What this platform's metadata serves no native build of, the facts the
    // plan of a way back warns from (ADR 0025).
    const buildWarning = useCallback(
      (service: NativeBuildService) => nativeBuildWarning(t, builds, service, mode),
      [t, builds, mode],
    );

    // Horizon needs pcntl, which no metadata speaks of: the platform's name
    // is the fact here.
    const windowsWarning = useCallback(
      (service: string): string | undefined =>
        isWindows()
          ? t("{{service}} is not available in native mode on Windows.", { service })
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
                          ? { ...opt, warning: buildWarning("valkey") }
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
              <field.FeatureCardField {...features.scout} warning={buildWarning("typesense")} />
            )}
          />

          <form.AppField
            name="s3Storage"
            children={(field) => (
              <field.FeatureCardField {...features.s3Storage} warning={buildWarning("garage")} />
            )}
          />
        </div>
      </FormSection>
    );
  },
});
