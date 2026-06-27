import { useQuery, useMutation, useQueryClient } from "@tanstack/react-query";
import { useMemo, useState } from "react";
import * as api from "@/lib/api";
import { vpQueries } from "@/lib/queries/vp";
import { vpKeys } from "@/lib/query-keys";
import { getFirstMutationError } from "@/lib/mutation-utils";
import { getErrorMessage } from "@/lib/utils";

export function useVpStatus() {
  return useQuery(vpQueries.status());
}

export function useVpUpdateCheck() {
  return useQuery(vpQueries.updateCheck());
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

export interface MergedNodeVersion {
  version: string;
  isInstalled: boolean;
  isDefault: boolean;
  lts: string | null;
}

export function useJsRuntime() {
  const queryClient = useQueryClient();
  const { data: vpStatus } = useVpStatus();
  const { data: vpUpdate } = useVpUpdateCheck();
  const { data: installed = [] } = useVpVersions();
  const { data: remote = [] } = useVpRemoteVersions();

  const installVpMutation = useInstallVp();
  const upgradeVpMutation = useUpgradeVp();
  const removeVpMutation = useRemoveVp();
  const installMutation = useVpInstall();
  const uninstallMutation = useVpUninstall();
  const defaultMutation = useVpDefault();

  const [isRefreshing, setIsRefreshing] = useState(false);

  const vpMissing = !vpStatus || vpStatus === "Missing";
  const vpReady =
    vpStatus && typeof vpStatus === "object" && "Ready" in vpStatus ? vpStatus.Ready : null;
  const vpVersion = vpReady?.version ?? null;
  const vpUpdateAvailable = vpUpdate?.update_available ?? false;
  const vpLatestVersion = vpUpdate?.latest_version ?? null;

  const isOperating =
    installVpMutation.isPending ||
    upgradeVpMutation.isPending ||
    removeVpMutation.isPending ||
    installMutation.isPending ||
    uninstallMutation.isPending ||
    defaultMutation.isPending;

  const mutationError = getFirstMutationError([
    installVpMutation,
    upgradeVpMutation,
    removeVpMutation,
    installMutation,
    uninstallMutation,
    defaultMutation,
  ]);
  const error = mutationError ? getErrorMessage(mutationError, "Unknown error") : null;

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
    await queryClient.invalidateQueries({ queryKey: vpKeys.all });
    setIsRefreshing(false);
  };

  return {
    vpMissing,
    vpVersion,
    vpUpdateAvailable,
    vpLatestVersion,
    vpInstallPending: installVpMutation.isPending,
    vpUpgradePending: upgradeVpMutation.isPending,
    versions,
    isRefreshing,
    isOperating,
    error,
    refresh,
    installVp: () => installVpMutation.mutate(),
    upgradeVp: () => upgradeVpMutation.mutate(),
    removeVp: () => removeVpMutation.mutate(),
    installNode: (version: string) => installMutation.mutate(version),
    uninstallNode: (version: string) => uninstallMutation.mutate(version),
    setDefaultNode: (version: string) => defaultMutation.mutate(version),
  };
}
