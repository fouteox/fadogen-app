import { createFileRoute } from "@tanstack/react-router";
import { HardDrive } from "lucide-react";
import { garageApi } from "@/lib/api";
import { createSingletonRoute } from "@/lib/create-singleton-route";
import type { GarageStatusResponse } from "@/types";

const { loader, Component } = createSingletonRoute<GarageStatusResponse>({
  icon: HardDrive,
  serviceId: "garage",
  api: garageApi,
  defaultPort: 3900,
  windowsUnsupported: true,
  getPort: (s) => s.config?.s3Port ?? null,
  learnMoreUrl: "https://garagehq.deuxfleurs.fr/",
  i18n: (t) => ({
    serviceName: t("Garage"),
    portLabel: t("S3 Port"),
    portHint: t("RPC port will be S3 port + 1, Admin port will be S3 port + 3"),
    windowsMessage: t("Garage is not available on Windows. Only macOS and Linux are supported."),
    emptyTitle: t("Garage S3 Storage"),
    emptyDescription: t(
      "An S3-compatible storage server for local development. Perfect for testing file uploads, S3 integrations, and static asset storage.",
    ),
    removeDescription: t(
      "Are you sure you want to remove Garage? This will delete all stored data. This action cannot be undone.",
    ),
  }),
});

export const Route = createFileRoute("/garage")({
  codeSplitGroupings: [],
  loader,
  component: Component,
});
