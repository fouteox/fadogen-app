import { createFileRoute } from "@tanstack/react-router";
import { Radio } from "lucide-react";
import { reverbApi } from "@/lib/api";
import { createSingletonRoute } from "@/lib/create-singleton-route";
import type { ReverbStatusResponse } from "@/types";

const { loader, Component } = createSingletonRoute<ReverbStatusResponse>({
  icon: Radio,
  serviceId: "reverb",
  api: reverbApi,
  defaultPort: 8080,
  getPort: (s) => s.config?.port ?? null,
  learnMoreUrl: "https://laravel.com/docs/reverb",
  envVariables: `REVERB_APP_ID=1001
REVERB_APP_KEY=laravel-fadogen
REVERB_APP_SECRET=secret
REVERB_HOST="reverb.dev.localhost"
REVERB_PORT=443
REVERB_SCHEME=https`,
  i18n: (t) => ({
    serviceName: t("Reverb"),
    portLabel: t("Port"),
    emptyTitle: t("Laravel Reverb"),
    emptyDescription: t(
      "A WebSocket server for real-time communication. Installing via Fadogen provides a shared instance with automatic HTTPS — no need to run artisan commands per project.",
    ),
    removeDescription: t("Are you sure you want to remove Reverb? This action cannot be undone."),
  }),
});

export const Route = createFileRoute("/reverb")({
  codeSplitGroupings: [],
  loader,
  component: Component,
});
