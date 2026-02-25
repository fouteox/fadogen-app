import { useTranslation } from "react-i18next";
import { createFileRoute } from "@tanstack/react-router";
import { Radio } from "lucide-react";
import { reverbApi } from "@/lib/api";
import { singletonServiceKeys } from "@/lib/query-keys";
import { singletonServiceLoader } from "@/lib/queries/singleton-service";
import {
  SingletonServicePage,
  type SingletonServicePageConfig,
} from "@/components/singleton-service-page";
import type { ReverbStatusResponse } from "@/types";

const REVERB_CONFIG: Omit<
  SingletonServicePageConfig<ReverbStatusResponse>,
  "serviceName" | "portLabel" | "emptyTitle" | "emptyDescription" | "removeDescription"
> = {
  icon: Radio,

  queryKey: singletonServiceKeys.reverb(),
  serviceId: "reverb",
  getStatus: reverbApi.getStatus,
  install: reverbApi.install,
  remove: reverbApi.remove,
  start: reverbApi.start,
  stop: reverbApi.stop,
  updateConfig: reverbApi.updateConfig,
  update: reverbApi.update,
  downloadEventChannel: "reverb:download_progress",

  logsQueryKey: singletonServiceKeys.logs("reverb"),
  getLogs: reverbApi.getLogs,
  clearLogs: reverbApi.clearLogs,
  logEventChannel: "reverb:log",

  defaultPort: 8080,

  getPort: (s) => s.config?.port ?? null,

  learnMoreUrl: "https://laravel.com/docs/reverb",

  envVariables: `REVERB_APP_ID=1001
REVERB_APP_KEY=laravel-fadogen
REVERB_APP_SECRET=secret
REVERB_HOST="reverb.dev.localhost"
REVERB_PORT=443
REVERB_SCHEME=https`,
};

export const Route = createFileRoute("/reverb")({
  loader: singletonServiceLoader(REVERB_CONFIG),
  component: ReverbPage,
});

function ReverbPage() {
  const { t } = useTranslation();
  return (
    <SingletonServicePage
      config={{
        ...REVERB_CONFIG,
        serviceName: t("Reverb"),
        portLabel: t("Port"),
        emptyTitle: t("Laravel Reverb"),
        emptyDescription: t(
          "A WebSocket server for real-time communication. Installing via Spin provides a shared instance with automatic HTTPS — no need to run artisan commands per project.",
        ),
        removeDescription: t(
          "Are you sure you want to remove Reverb? This action cannot be undone.",
        ),
      }}
    />
  );
}
