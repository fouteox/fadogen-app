import { useQuery } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { phpKeys, composerKeys } from "@/lib/query-keys";
import { phpQueries, composerQueries } from "@/lib/queries/php";
import { useRuntimeWithCompanion } from "@/hooks/queries/use-runtime-with-companion";
import { OPERATING_IDS, DOWNLOAD_IDS } from "@/lib/service-ids";
import type { PhpVersion } from "@/types";

export function usePhpVersions(enabled = true) {
  return useQuery({
    ...phpQueries.versions(),
    enabled,
    select: (data: PhpVersion[]) => [...data].sort((a, b) => b.version.localeCompare(a.version)),
  });
}

function useComposerInfo() {
  return useQuery(composerQueries.info());
}

export function usePhpRuntime() {
  const versionsQuery = usePhpVersions();
  const companionQuery = useComposerInfo();

  return useRuntimeWithCompanion<PhpVersion>({
    runtime: {
      toolId: OPERATING_IDS.PHP,
      downloadToolId: DOWNLOAD_IDS.PHP,
      queryKey: phpKeys.versions(),
      versionKey: "version",
      versionsQuery,
      refreshFn: api.listPhpVersions,
      api: {
        download: api.downloadPhpVersion,
        update: api.updatePhpVersion,
        remove: api.removePhpVersion,
        setDefault: api.setDefaultPhpVersion,
      },
    },
    companion: {
      operatingId: OPERATING_IDS.PHP,
      downloadId: DOWNLOAD_IDS.COMPOSER,
      queryKey: composerKeys.info(),
      companionQuery,
      refreshFn: api.getComposerInfo,
      installOrUpdate: api.updateComposer,
    },
  });
}
