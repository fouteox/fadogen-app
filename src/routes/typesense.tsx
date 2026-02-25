import { useTranslation } from "react-i18next";
import { createFileRoute } from "@tanstack/react-router";
import { Search } from "lucide-react";
import { typesenseApi } from "@/lib/api";
import { singletonServiceKeys } from "@/lib/query-keys";
import { singletonServiceLoader } from "@/lib/queries/singleton-service";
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
  serviceId: "typesense",
  getStatus: typesenseApi.getStatus,
  install: typesenseApi.install,
  remove: typesenseApi.remove,
  start: typesenseApi.start,
  stop: typesenseApi.stop,
  updateConfig: typesenseApi.updateConfig,
  update: typesenseApi.update,
  downloadEventChannel: "typesense:download_progress",

  logsQueryKey: singletonServiceKeys.logs("typesense"),
  getLogs: typesenseApi.getLogs,
  clearLogs: typesenseApi.clearLogs,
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
  loader: singletonServiceLoader(TYPESENSE_CONFIG),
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
