import { createFileRoute } from "@tanstack/react-router";
import { Search } from "lucide-react";
import { typesenseApi } from "@/lib/api";
import { createSingletonRoute } from "@/lib/create-singleton-route";
import type { TypesenseStatusResponse } from "@/types";

const { loader, Component } = createSingletonRoute<TypesenseStatusResponse>({
  icon: Search,
  serviceId: "typesense",
  api: typesenseApi,
  defaultPort: 8108,
  windowsUnsupported: true,
  getPort: (s) => s.config?.port ?? null,
  learnMoreUrl: "https://typesense.org/",
  envVariables: `TYPESENSE_API_KEY=fadogen-typesense-key
TYPESENSE_HOST=typesense.dev.localhost
TYPESENSE_PORT=443
TYPESENSE_PROTOCOL=https`,
  i18n: (t) => ({
    serviceName: t("Typesense"),
    portLabel: t("Port"),
    windowsMessage: t("Typesense is not available on Windows. Only macOS and Linux are supported."),
    emptyTitle: t("Typesense Search Server"),
    emptyDescription: t(
      "A fast, typo-tolerant search engine for local development. Perfect for testing Laravel Scout, full-text search, and autocomplete features.",
    ),
    removeDescription: t(
      "Are you sure you want to remove Typesense? This will delete all indexed data. This action cannot be undone.",
    ),
  }),
});

export const Route = createFileRoute("/typesense")({
  codeSplitGroupings: [],
  loader,
  component: Component,
});
