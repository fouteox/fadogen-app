import { useCallback, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { useStore } from "@tanstack/react-form";
import { withForm } from "@/hooks/form";
import { ChevronDown } from "lucide-react";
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
      <details className="group/features rounded-lg border">
        <summary className="flex cursor-pointer list-none items-center gap-3 rounded-lg px-4 py-3 hover:bg-muted/50 focus-visible:outline-2 [&::-webkit-details-marker]:hidden">
          <div className="min-w-0 flex-1">
            <span className="text-sm font-semibold">{t("Optional Features")}</span>
            <form.Subscribe
              selector={(s) => s.values}
              children={(values) => {
                const enabled = [
                  values.queueService !== QueueService.none && t("Queue"),
                  values.taskScheduler && features.taskScheduler.label,
                  values.reverb && features.reverb.label,
                  values.octane && features.octane.label,
                  values.scout && features.scout.label,
                  values.s3Storage && features.s3Storage.label,
                ].filter(Boolean);
                return (
                  <span className="block text-xs text-muted-foreground">
                    {enabled.length
                      ? t("Enabled features: {{features}}", { features: enabled.join(", ") })
                      : [
                          t("Queue"),
                          features.taskScheduler.label,
                          features.reverb.label,
                          features.octane.label,
                          features.scout.label,
                          features.s3Storage.label,
                        ].join(", ")}
                  </span>
                );
              }}
            />
          </div>
          <ChevronDown className="size-4 shrink-0 group-open/features:rotate-180" />
        </summary>
        <div className="space-y-4 border-t p-4">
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

          <div className="grid gap-2 @[30rem]:grid-cols-2">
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
        </div>
      </details>
    );
  },
});
