import { useTranslation } from "react-i18next";
import { createFileRoute } from "@tanstack/react-router";
import { Search } from "lucide-react";
import {
  getTypesenseStatus,
  installTypesense,
  removeTypesense,
  startTypesense,
  stopTypesense,
  updateTypesenseConfig,
  getTypesenseLogs,
  clearTypesenseLogs,
  updateTypesense,
} from "@/lib/api";
import { singletonServiceKeys } from "@/lib/query-keys";
import { modeQueries } from "@/lib/queries/mode";
import {
  SingletonServicePage,
  type SingletonServicePageConfig,
} from "@/components/singleton-service-page";
import type { TypesenseStatusResponse } from "@/types";

const TYPESENSE_CONFIG: Omit<
  SingletonServicePageConfig<TypesenseStatusResponse>,
  | "serviceName"
  | "portLabel"
  | "windowsMessage"
  | "emptyTitle"
  | "emptyDescription"
  | "removeDescription"
> = {
  icon: Search,

  queryKey: singletonServiceKeys.typesense(),
  getStatus: getTypesenseStatus,
  install: installTypesense,
  remove: removeTypesense,
  start: startTypesense,
  stop: stopTypesense,
  updateConfig: updateTypesenseConfig,
  update: updateTypesense,
  downloadEventChannel: "typesense:download_progress",

  logsQueryKey: singletonServiceKeys.logs("typesense"),
  getLogs: getTypesenseLogs,
  clearLogs: clearTypesenseLogs,
  logEventChannel: "typesense:log",

  defaultPort: 8108,

  windowsUnsupported: true,

  getPort: (s) => s.config?.port ?? null,

  learnMoreUrl: "https://typesense.org/",

  envVariables: `TYPESENSE_API_KEY=fadogen-typesense-key
TYPESENSE_HOST=typesense.dev.localhost
TYPESENSE_PORT=443
TYPESENSE_PROTOCOL=https`,
};

export const Route = createFileRoute("/typesense")({
  loader: ({ context: { queryClient } }) =>
    Promise.all([
      queryClient.ensureQueryData({
        queryKey: TYPESENSE_CONFIG.queryKey,
        queryFn: TYPESENSE_CONFIG.getStatus,
      }),
      queryClient.ensureQueryData(modeQueries.status()),
    ]),
  component: TypesensePage,
});

function TypesensePage() {
  const { t } = useTranslation();
  return (
    <SingletonServicePage
      config={{
        ...TYPESENSE_CONFIG,
        serviceName: t("Typesense"),
        portLabel: t("Port"),
        windowsMessage: t(
          "Typesense is not available on Windows. Only macOS and Linux are supported.",
        ),
        emptyTitle: t("Typesense Search Server"),
        emptyDescription: t(
          "A fast, typo-tolerant search engine for local development. Perfect for testing Laravel Scout, full-text search, and autocomplete features.",
        ),
        removeDescription: t(
          "Are you sure you want to remove Typesense? This will delete all indexed data. This action cannot be undone.",
        ),
      }}
    />
  );
}
