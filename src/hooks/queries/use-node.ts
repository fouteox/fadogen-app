import { useQuery } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { nodeKeys, bunKeys } from "@/lib/query-keys";
import { nodeQueries, bunQueries } from "@/lib/queries/node";
import { useRuntimeWithCompanion } from "@/hooks/queries/use-runtime-with-companion";
import { OPERATING_IDS, DOWNLOAD_IDS } from "@/lib/service-ids";
import type { NodeVersion } from "@/types";

export function useNodeVersions() {
  return useQuery({
    ...nodeQueries.versions(),
    select: (data: NodeVersion[]) =>
      [...data].sort((a, b) => parseInt(b.major) - parseInt(a.major)),
  });
}

function useBunInfo() {
  return useQuery(bunQueries.info());
}

export function useNodeRuntime() {
  const versionsQuery = useNodeVersions();
  const companionQuery = useBunInfo();

  return useRuntimeWithCompanion<NodeVersion>({
    runtime: {
      toolId: OPERATING_IDS.JS,
      downloadToolId: DOWNLOAD_IDS.NODE,
      queryKey: nodeKeys.versions(),
      versionKey: "major",
      versionsQuery,
      refreshFn: api.listNodeVersions,
      api: {
        download: api.downloadNodeVersion,
        update: api.updateNodeVersion,
        remove: api.removeNodeVersion,
        setDefault: api.setDefaultNodeVersion,
      },
    },
    companion: {
      operatingId: OPERATING_IDS.JS,
      downloadId: DOWNLOAD_IDS.BUN,
      queryKey: bunKeys.info(),
      companionQuery,
      refreshFn: api.getBunInfo,
      installOrUpdate: api.installBun,
      remove: api.removeBun,
    },
  });
}
