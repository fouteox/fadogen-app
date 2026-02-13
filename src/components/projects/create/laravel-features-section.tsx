import { useEffect } from "react";
import { useTranslation } from "react-i18next";
import { withForm } from "@/hooks/form";
import { SectionHeading } from "@/components/composed/section-heading";
import {
  projectFormOpts,
  resolveOptions,
  QueueService,
  QueueBackend,
  QUEUE_SERVICE_OPTIONS_KEY,
  showsQueueBackend,
  availableQueueBackends,
} from "@/lib/schemas/project-creation";

export const LaravelFeaturesSection = withForm({
  ...projectFormOpts,
  render: function Render({ form }) {
    const { t } = useTranslation();

    return (
      <section>
        <SectionHeading>{t("Optional Features")}</SectionHeading>
        <div className="space-y-4">
          <form.AppField
            name="queueService"
            children={(field) => (
              <field.SelectField
                label={t("Queue")}
                options={resolveOptions(QUEUE_SERVICE_OPTIONS_KEY, t)}
              />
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
                  setQueueBackend={(v) =>
                    form.setFieldValue("queueBackend", v)
                  }
                />
                {showsQueueBackend(queueService) && (
                  <form.AppField
                    name="queueBackend"
                    children={(field) => (
                      <field.SelectField
                        label={t("Queue Backend")}
                        options={availableQueueBackends(queueService)}
                      />
                    )}
                  />
                )}
              </>
            )}
          />

          <form.AppField
            name="taskScheduler"
            children={(field) => (
              <field.SwitchField label={t("Task Scheduler")} />
            )}
          />

          <form.AppField
            name="reverb"
            children={(field) => <field.SwitchField label="Reverb" />}
          />

          <form.AppField
            name="octane"
            children={(field) => <field.SwitchField label="Octane" />}
          />

          <form.AppField
            name="scout"
            children={(field) => <field.SwitchField label="Scout" />}
          />

          <form.AppField
            name="s3Storage"
            children={(field) => (
              <field.SwitchField label={t("S3 Storage")} />
            )}
          />
        </div>
      </section>
    );
  },
});

// Resets queueBackend to "valkey" when it becomes invalid for the current queueService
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
    const backends = availableQueueBackends(queueService);
    if (!backends.some((b) => b.value === queueBackend)) {
      setQueueBackend(QueueBackend.valkey);
    }
  }, [queueService, queueBackend, setQueueBackend]);

  return null;
}
