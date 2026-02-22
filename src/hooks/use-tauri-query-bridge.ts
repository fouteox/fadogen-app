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
import {
  PROJECT_CREATED,
  PROJECT_DELETED,
  PROJECT_UPDATED,
  TEAM_BLOB_UPDATED,
  INVITE_JOIN_ACCEPTED,
  TEAM_EVICTED,
  PERSONAL_BLOB_UPDATED,
  MODE_CHANGED,
  SERVICES_READY,
  SERVICE_INSTALL_COMPLETE,
  SERVICE_UPDATE_COMPLETE,
  SERVICE_STATUS_CHANGED,
  METADATA_LOADED,
  PHP_DOWNLOAD_COMPLETE,
  COMPOSER_DOWNLOAD_COMPLETE,
  NODE_DOWNLOAD_COMPLETE,
  BUN_DOWNLOAD_COMPLETE,
  REVERB_INSTALL_COMPLETE,
  GARAGE_INSTALL_COMPLETE,
  TYPESENSE_INSTALL_COMPLETE,
  MAILPIT_INSTALL_COMPLETE,
  TUNNEL_STATE,
} from "@/lib/tauri-events";

interface EventMapping {
  event: string;
  invalidate: readonly (readonly string[])[];
}

const EVENT_MAPPINGS: EventMapping[] = [
  // Projects
  { event: PROJECT_CREATED, invalidate: [projectKeys.all] },
  { event: PROJECT_DELETED, invalidate: [projectKeys.all] },
  { event: PROJECT_UPDATED, invalidate: [projectKeys.all] },
  // Teams & Blob
  {
    event: TEAM_BLOB_UPDATED,
    invalidate: [teamKeys.all, integrationKeys.all, serverKeys.all],
  },
  { event: INVITE_JOIN_ACCEPTED, invalidate: [teamKeys.all] },
  { event: TEAM_EVICTED, invalidate: [teamKeys.all] },
  {
    event: PERSONAL_BLOB_UPDATED,
    invalidate: [teamKeys.all, profileKeys.all],
  },
  // Mode
  {
    event: MODE_CHANGED,
    invalidate: [modeKeys.all, caddyKeys.all, datastoreKeys.all, singletonServiceKeys.all],
  },
  // Services ready
  { event: SERVICES_READY, invalidate: [caddyKeys.all] },
  // Datastore
  { event: SERVICE_INSTALL_COMPLETE, invalidate: [datastoreKeys.all] },
  { event: SERVICE_UPDATE_COMPLETE, invalidate: [datastoreKeys.all] },
  { event: SERVICE_STATUS_CHANGED, invalidate: [datastoreKeys.all] },
  // Metadata loaded (PHP/Node versions updated from remote)
  {
    event: METADATA_LOADED,
    invalidate: [phpKeys.all, composerKeys.all, nodeKeys.all, bunKeys.all, datastoreKeys.all],
  },
  // PHP
  { event: PHP_DOWNLOAD_COMPLETE, invalidate: [phpKeys.all, composerKeys.all] },
  // Composer
  { event: COMPOSER_DOWNLOAD_COMPLETE, invalidate: [phpKeys.all, composerKeys.all] },
  // Node
  { event: NODE_DOWNLOAD_COMPLETE, invalidate: [nodeKeys.all] },
  // Bun
  { event: BUN_DOWNLOAD_COMPLETE, invalidate: [bunKeys.all] },
  // Singleton services
  { event: REVERB_INSTALL_COMPLETE, invalidate: [singletonServiceKeys.reverb()] },
  { event: GARAGE_INSTALL_COMPLETE, invalidate: [singletonServiceKeys.garage()] },
  { event: TYPESENSE_INSTALL_COMPLETE, invalidate: [singletonServiceKeys.typesense()] },
  { event: MAILPIT_INSTALL_COMPLETE, invalidate: [singletonServiceKeys.mailpit()] },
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
        TUNNEL_STATE,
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
