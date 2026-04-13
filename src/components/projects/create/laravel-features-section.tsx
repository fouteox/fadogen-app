import { useEffect, useMemo } from "react";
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

    const windowsWarning = isWindows()
      ? (service: string) =>
          t(
            "{{service}} is not available in native mode on Windows. Use Docker mode for full support.",
            { service },
          )
      : () => undefined;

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
          children={(field) => (
            <field.OptionCardGroupField label={t("Queue")} options={qsOptions} columns={3} />
          )}
        />

        <form.Subscribe
          selector={(s) => ({
            queueService: s.values.queueService,
            queueBackend: s.values.queueBackend,
          })}
          children={({ queueService, queueBackend }) => (
            <>
              <QueueBackendGuard
                queueService={queueService}
                queueBackend={queueBackend}
                setQueueBackend={(v) => form.setFieldValue("queueBackend", v)}
              />
              {showsQueueBackend(queueService) && (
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
              )}
            </>
          )}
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

function QueueBackendGuard({
  queueService,
  queueBackend,
  setQueueBackend,
}: {
  queueService: QueueService;
  queueBackend: QueueBackend;
  setQueueBackend: (v: QueueBackend) => void;
}) {
  useEffect(() => {
    if (queueService === QueueService.none) return;
    if (!availableQueueBackendValues(queueService).includes(queueBackend)) {
      setQueueBackend(QueueBackend.valkey);
    }
  }, [queueService, queueBackend, setQueueBackend]);

  return null;
}
