import { useQuery, useMutation, useQueryClient } from "@tanstack/react-query";
import { useMemo, useState } from "react";
import * as api from "@/lib/api";
import { vpQueries, bunQueries } from "@/lib/queries/vp";
import { vpKeys, bunKeys } from "@/lib/query-keys";
import { useServiceOpsStore } from "@/stores/service-operations";
import { DOWNLOAD_IDS } from "@/lib/service-ids";
import { getErrorMessage } from "@/lib/utils";

export function useVpStatus() {
  return useQuery(vpQueries.status());
}

export function useVpVersions() {
  return useQuery({
    ...vpQueries.versions(),
    select: (data) =>
      [...data].sort((a, b) => b.version.localeCompare(a.version, undefined, { numeric: true })),
  });
}

export function useVpRemoteVersions() {
  return useQuery(vpQueries.remoteVersions());
}

export function useBunInfo() {
  return useQuery(bunQueries.info());
}

export function useInstallVp() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => api.installVp(),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: vpKeys.all });
    },
  });
}

export function useUpgradeVp() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => api.upgradeVp(),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: vpKeys.all });
    },
  });
}

export function useRemoveVp() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => api.removeVp(),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: vpKeys.all });
    },
  });
}

export function useVpInstall() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (version: string) => api.vpEnvInstall(version),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: vpKeys.versions() });
    },
  });
}

export function useVpUninstall() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (version: string) => api.vpEnvUninstall(version),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: vpKeys.versions() });
    },
  });
}

export function useVpDefault() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (version: string) => api.vpEnvDefault(version),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: vpKeys.versions() });
    },
  });
}

export function useInstallBun() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => api.installBun(),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: bunKeys.info() });
    },
  });
}

export function useRemoveBun() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => api.removeBun(),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: bunKeys.info() });
    },
  });
}

export interface MergedNodeVersion {
  version: string;
  isInstalled: boolean;
  isDefault: boolean;
  lts: string | null;
}

export function useJsRuntime() {
  const queryClient = useQueryClient();
  const { data: vpStatus } = useVpStatus();
  const { data: installed = [] } = useVpVersions();
  const { data: remote = [] } = useVpRemoteVersions();
  const { data: bunInfo = null } = useBunInfo();

  const installVpMutation = useInstallVp();
  const upgradeVpMutation = useUpgradeVp();
  const removeVpMutation = useRemoveVp();
  const installMutation = useVpInstall();
  const uninstallMutation = useVpUninstall();
  const defaultMutation = useVpDefault();
  const installBunMutation = useInstallBun();
  const removeBunMutation = useRemoveBun();

  const [isRefreshing, setIsRefreshing] = useState(false);

  const bunDownloadProgress = useServiceOpsStore(
    (s) => s.downloadProgress[DOWNLOAD_IDS.BUN] ?? null,
  );
  const bunInstallPhase = useServiceOpsStore((s) => s.installPhases[DOWNLOAD_IDS.BUN] ?? null);

  const vpMissing = !vpStatus || vpStatus === "Missing";
  const vpReady =
    vpStatus && typeof vpStatus === "object" && "Ready" in vpStatus ? vpStatus.Ready : null;
  const vpVersion = vpReady?.version ?? null;
  const vpUpdateAvailable = vpReady?.update_available ?? false;
  const vpLatestVersion = vpReady?.latest_version ?? null;

  const isOperating =
    installVpMutation.isPending ||
    upgradeVpMutation.isPending ||
    removeVpMutation.isPending ||
    installMutation.isPending ||
    uninstallMutation.isPending ||
    defaultMutation.isPending ||
    installBunMutation.isPending ||
    removeBunMutation.isPending;

  const error = [
    installVpMutation.error,
    upgradeVpMutation.error,
    removeVpMutation.error,
    installMutation.error,
    uninstallMutation.error,
    defaultMutation.error,
    installBunMutation.error,
    removeBunMutation.error,
  ]
    .filter(Boolean)
    .map((e) => getErrorMessage(e, "Unknown error"))
    .join("; ");

  const versions = useMemo((): MergedNodeVersion[] => {
    const merged = new Map<string, MergedNodeVersion>();

    const hasExplicitDefault = installed.some((v) => v.default);
    const hasCurrent = installed.some((v) => v.current);
    const singleInstalled = installed.length === 1;

    for (const v of installed) {
      const isEffectiveDefault =
        v.default || (!hasExplicitDefault && (v.current || (singleInstalled && !hasCurrent)));
      merged.set(v.version, {
        version: v.version,
        isInstalled: true,
        isDefault: isEffectiveDefault,
        lts: null,
      });
    }

    const installedMajors = new Set(installed.map((v) => v.version.split(".")[0]));
    const seenMajors = new Set<string>();

    for (const rv of remote) {
      const major = rv.version.split(".")[0];
      const ltsName = rv.lts ?? null;

      const existing = merged.get(rv.version);
      if (existing) {
        existing.lts = ltsName;
        seenMajors.add(major);
      } else if (!seenMajors.has(major) && !installedMajors.has(major)) {
        seenMajors.add(major);
        merged.set(rv.version, {
          version: rv.version,
          isInstalled: false,
          isDefault: false,
          lts: ltsName,
        });
      }
    }

    return [...merged.values()].sort((a, b) =>
      b.version.localeCompare(a.version, undefined, { numeric: true }),
    );
  }, [installed, remote]);

  const refresh = async () => {
    setIsRefreshing(true);
    await Promise.all([
      queryClient.invalidateQueries({ queryKey: vpKeys.all }),
      queryClient.invalidateQueries({ queryKey: bunKeys.info() }),
    ]);
    setIsRefreshing(false);
  };

  return {
    vpMissing,
    vpVersion,
    vpUpdateAvailable,
    vpLatestVersion,
    vpInstallPending: installVpMutation.isPending,
    vpUpgradePending: upgradeVpMutation.isPending,
    bunInfo,
    bunDownloadProgress,
    bunInstallPhase,
    versions,
    isRefreshing,
    isOperating,
    error: error || null,
    refresh,
    installVp: () => installVpMutation.mutate(),
    upgradeVp: () => upgradeVpMutation.mutate(),
    removeVp: () => removeVpMutation.mutate(),
    installNode: (version: string) => installMutation.mutate(version),
    uninstallNode: (version: string) => uninstallMutation.mutate(version),
    setDefaultNode: (version: string) => defaultMutation.mutate(version),
    installBun: () => installBunMutation.mutate(),
    removeBun: () => removeBunMutation.mutate(),
  };
}
