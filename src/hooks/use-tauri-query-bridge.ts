import { useEffect } from "react";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { queryClient } from "@/lib/query-client";
import {
  projectKeys,
  profileKeys,
  teamKeys,
  integrationKeys,
  serverKeys,
  datastoreKeys,
  caddyKeys,
  modeKeys,
  phpKeys,
  composerKeys,
  nodeKeys,
  bunKeys,
  singletonServiceKeys,
  tunnelKeys,
} from "@/lib/query-keys";

interface EventMapping {
  event: string;
  invalidate: readonly (readonly string[])[];
}

const EVENT_MAPPINGS: EventMapping[] = [
  // Projects
  {
    event: "project-created",
    invalidate: [projectKeys.all],
  },
  {
    event: "project-deleted",
    invalidate: [projectKeys.all],
  },
  {
    event: "project-updated",
    invalidate: [projectKeys.all],
  },
  // Teams & Blob
  {
    event: "team:blob-updated",
    invalidate: [teamKeys.all, integrationKeys.all, serverKeys.all],
  },
  {
    event: "invite:join-accepted",
    invalidate: [teamKeys.all],
  },
  {
    event: "team:evicted",
    invalidate: [teamKeys.all],
  },
  {
    event: "personal:blob-updated",
    invalidate: [teamKeys.all, profileKeys.all],
  },
  // Mode
  {
    event: "mode:changed",
    invalidate: [modeKeys.all, caddyKeys.all, datastoreKeys.all, singletonServiceKeys.all],
  },
  // Services ready
  {
    event: "services:ready",
    invalidate: [caddyKeys.all],
  },
  // Datastore
  {
    event: "service-install-complete",
    invalidate: [datastoreKeys.all],
  },
  {
    event: "service-update-complete",
    invalidate: [datastoreKeys.all],
  },
  {
    event: "service:status-changed",
    invalidate: [datastoreKeys.all],
  },
  // Metadata loaded (PHP/Node versions updated from remote)
  {
    event: "metadata-loaded",
    invalidate: [phpKeys.all, composerKeys.all, nodeKeys.all, bunKeys.all, datastoreKeys.all],
  },
  // PHP
  {
    event: "php-download-complete",
    invalidate: [phpKeys.all, composerKeys.all],
  },
  // Composer
  {
    event: "composer-download-complete",
    invalidate: [phpKeys.all, composerKeys.all],
  },
  // Node
  {
    event: "node-download-complete",
    invalidate: [nodeKeys.all],
  },
  // Bun
  {
    event: "bun-download-complete",
    invalidate: [bunKeys.all],
  },
  // Singleton services
  {
    event: "reverb-install-complete",
    invalidate: [singletonServiceKeys.reverb()],
  },
  {
    event: "garage-install-complete",
    invalidate: [singletonServiceKeys.garage()],
  },
  {
    event: "typesense-install-complete",
    invalidate: [singletonServiceKeys.typesense()],
  },
  {
    event: "mailpit-install-complete",
    invalidate: [singletonServiceKeys.mailpit()],
  },
];

export function useTauriQueryBridge() {
  useEffect(() => {
    const unlisteners: Promise<UnlistenFn>[] = [];

    for (const mapping of EVENT_MAPPINGS) {
      const promise = listen(mapping.event, () => {
        for (const queryKey of mapping.invalidate) {
          void queryClient.invalidateQueries({ queryKey });
        }
      });
      unlisteners.push(promise);
    }

    // Tunnel state: update query data directly from event payload
    unlisteners.push(
      listen<{ projectId: string; state: import("@/types").TunnelState }>(
        "tunnel:state",
        (event) => {
          queryClient.setQueryData<Record<string, import("@/types").TunnelState>>(
            tunnelKeys.statuses(),
            (old) => ({
              ...old,
              [event.payload.projectId]: event.payload.state,
            }),
          );
        },
      ),
    );

    return () => {
      for (const promise of unlisteners) {
        void promise.then((fn) => fn());
      }
    };
  }, []);
}
