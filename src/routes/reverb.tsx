import { useTranslation } from "react-i18next";
import { createFileRoute } from "@tanstack/react-router";
import { Radio } from "lucide-react";
import {
  getReverbStatus,
  installReverb,
  removeReverb,
  startReverb,
  stopReverb,
  updateReverbConfig,
  getReverbLogs,
  clearReverbLogs,
  updateReverb,
} from "@/lib/api";
import { singletonServiceKeys } from "@/lib/query-keys";
import { modeQueries } from "@/lib/queries/mode";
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
  getStatus: getReverbStatus,
  install: installReverb,
  remove: removeReverb,
  start: startReverb,
  stop: stopReverb,
  updateConfig: updateReverbConfig,
  update: updateReverb,
  downloadEventChannel: "reverb:download_progress",

  logsQueryKey: singletonServiceKeys.logs("reverb"),
  getLogs: getReverbLogs,
  clearLogs: clearReverbLogs,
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
  loader: ({ context: { queryClient } }) =>
    Promise.all([
      queryClient.ensureQueryData({
        queryKey: REVERB_CONFIG.queryKey,
        queryFn: REVERB_CONFIG.getStatus,
      }),
      queryClient.ensureQueryData(modeQueries.status()),
    ]),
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
