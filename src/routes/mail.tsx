import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { openUrl } from "@tauri-apps/plugin-opener";
import { Toolbar } from "@/components/toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { LogsViewer } from "@/components/logs-viewer";
import { EnvVariablesDialog } from "@/components/env-variables-dialog";
import { ExternalLink, FileCode } from "lucide-react";
import { ErrorBanner } from "@/components/error-banner";
import { getErrorMessage } from "@/lib/utils";
import { clearMailpitLogs, getMailpitLogs, getMailpitStatus } from "@/lib/api";
import { singletonServiceKeys } from "@/lib/query-keys";
import { singletonServiceQueries } from "@/lib/queries/singleton-service";
import { useQueryLiveLogs } from "@/hooks/use-query-live-logs";

export const Route = createFileRoute("/mail")({
  loader: ({ context: { queryClient } }) =>
    queryClient.query({
      ...singletonServiceQueries.logs("mailpit", getMailpitLogs),
      staleTime: "static",
    }),
  component: MailPage,
});

const MAILPIT_ENV_VARIABLES = `MAIL_MAILER=smtp
MAIL_HOST=127.0.0.1
MAIL_PORT=1025
MAIL_USERNAME=null
MAIL_PASSWORD=null
MAIL_ENCRYPTION=null
MAIL_FROM_ADDRESS="hello@example.com"
MAIL_FROM_NAME="\${APP_NAME}"`;

function MailPage() {
  const { t } = useTranslation();
  const [showCredentialsDialog, setShowCredentialsDialog] = useState(false);
  const status = useQuery({
    queryKey: singletonServiceKeys.mailpit(),
    queryFn: getMailpitStatus,
    networkMode: "always",
  });
  const error = status.error ?? status.data?.startupError;
  const { logs, clearLogs } = useQueryLiveLogs({
    queryKey: singletonServiceKeys.logs("mailpit"),
    queryFn: getMailpitLogs,
    eventChannel: "mailpit:log",
    clearFn: clearMailpitLogs,
  });

  function handleOpenMailpit() {
    openUrl("https://mail.dev.localhost");
  }

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar
        title={t("Mail")}
        actions={
          <div className="flex items-center gap-1">
            <GlassIconButton
              onClick={() => setShowCredentialsDialog(true)}
              title={t("Environment Variables")}
            >
              <FileCode className="size-4" />
            </GlassIconButton>
            <GlassIconButton
              disabled={status.data?.status !== "running" || !!error}
              onClick={handleOpenMailpit}
              title={t("Open Mailpit")}
            >
              <ExternalLink className="size-4" />
            </GlassIconButton>
          </div>
        }
      />
      <div className="flex-1 overflow-y-auto p-4">
        <ErrorBanner
          className="mb-4"
          error={error ? getErrorMessage(error, t("An error occurred. Please try again.")) : null}
        />
        <LogsViewer logs={logs} onClear={clearLogs} />
      </div>

      <EnvVariablesDialog
        open={showCredentialsDialog}
        onOpenChange={setShowCredentialsDialog}
        serviceName="Mailpit"
        env={{ variables: MAILPIT_ENV_VARIABLES }}
      />
    </div>
  );
}
