import { Search } from "lucide-react";
import { typesenseApi } from "@/lib/api";
import { createSingletonRoute } from "@/lib/create-singleton-route";
import type { TypesenseStatusResponse } from "@/types";

/** The Typesense page, which a mounted test reads as the route renders it. */
export const typesensePage = createSingletonRoute<TypesenseStatusResponse>({
  icon: Search,
  serviceId: "typesense",
  api: typesenseApi,
  defaultPort: 8108,
  nativeBuild: "typesense",
  getPort: (s) => s.config?.port ?? null,
  learnMoreUrl: "https://typesense.org/",
  i18n: (t) => ({
    serviceName: t("Typesense"),
    portLabel: t("Port"),
    emptyTitle: t("Typesense Search Server"),
    emptyDescription: t(
      "A fast, typo-tolerant search engine for local development. Perfect for testing Laravel Scout, full-text search, and autocomplete features.",
    ),
    removeDescription: t(
      "Are you sure you want to remove Typesense? This will delete all indexed data. This action cannot be undone.",
    ),
  }),
});
