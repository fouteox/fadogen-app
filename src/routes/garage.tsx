import { useTranslation } from "react-i18next";
import { createFileRoute } from "@tanstack/react-router";
import { HardDrive } from "lucide-react";
import {
  getGarageStatus,
  installGarage,
  removeGarage,
  startGarage,
  stopGarage,
  updateGarageConfig,
  getGarageLogs,
  clearGarageLogs,
  updateGarage,
} from "@/lib/api";
import { singletonServiceKeys } from "@/lib/query-keys";
import { modeQueries } from "@/lib/queries/mode";
import {
  SingletonServicePage,
  type SingletonServicePageConfig,
} from "@/components/singleton-service-page";
import type { GarageStatusResponse } from "@/types";

const GARAGE_CONFIG: Omit<
  SingletonServicePageConfig<GarageStatusResponse>,
  | "serviceName"
  | "portLabel"
  | "portHint"
  | "windowsMessage"
  | "emptyTitle"
  | "emptyDescription"
  | "removeDescription"
> = {
  icon: HardDrive,

  queryKey: singletonServiceKeys.garage(),
  getStatus: getGarageStatus,
  install: installGarage,
  remove: removeGarage,
  start: startGarage,
  stop: stopGarage,
  updateConfig: updateGarageConfig,
  update: updateGarage,
  downloadEventChannel: "garage:download_progress",

  logsQueryKey: singletonServiceKeys.logs("garage"),
  getLogs: getGarageLogs,
  clearLogs: clearGarageLogs,
  logEventChannel: "garage:log",

  defaultPort: 3900,

  windowsUnsupported: true,

  getPort: (s) => s.config?.s3Port ?? null,

  learnMoreUrl: "https://garagehq.deuxfleurs.fr/",

  envVariables: `AWS_ACCESS_KEY_ID=GK6661646f67656e3067617261
AWS_SECRET_ACCESS_KEY=6661646f67656e67617261676573656372657430303030303030303030303030
AWS_ENDPOINT_URL=https://s3.dev.localhost
AWS_DEFAULT_REGION=garage`,
};

export const Route = createFileRoute("/garage")({
  loader: ({ context: { queryClient } }) =>
    Promise.all([
      queryClient.ensureQueryData({
        queryKey: GARAGE_CONFIG.queryKey,
        queryFn: GARAGE_CONFIG.getStatus,
      }),
      queryClient.ensureQueryData(modeQueries.status()),
    ]),
  component: GaragePage,
});

function GaragePage() {
  const { t } = useTranslation();
  return (
    <SingletonServicePage
      config={{
        ...GARAGE_CONFIG,
        serviceName: t("Garage"),
        portLabel: t("S3 Port"),
        portHint: t("RPC port will be S3 port + 1, Admin port will be S3 port + 3"),
        windowsMessage: t(
          "Garage is not available on Windows. Only macOS and Linux are supported.",
        ),
        emptyTitle: t("Garage S3 Storage"),
        emptyDescription: t(
          "An S3-compatible storage server for local development. Perfect for testing file uploads, S3 integrations, and static asset storage.",
        ),
        removeDescription: t(
          "Are you sure you want to remove Garage? This will delete all stored data. This action cannot be undone.",
        ),
      }}
    />
  );
}
