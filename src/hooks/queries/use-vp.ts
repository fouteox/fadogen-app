import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useMemo, useState } from "react";
import type { VpComponent } from "@/bindings";
import * as api from "@/lib/api";
import { vpQueries } from "@/lib/queries/vp";
import { vpKeys } from "@/lib/query-keys";
import { getFirstMutationError } from "@/lib/mutation-utils";
import { getErrorMessage } from "@/lib/utils";
import { buildVpCatalog, compareVersionsDesc } from "@/lib/vp-catalog";

export function useVpStatus() {
  return useQuery(vpQueries.status());
}

export function useVpUpdateCheck() {
  return useQuery(vpQueries.updateCheck());
}

export function useVpEnvList() {
  return useQuery(vpQueries.envList());
}

export function useVpEnvListRemote() {
  return useQuery(vpQueries.envListRemote());
}

/** Installed Node.js versions, newest first. */
export function useVpNodeVersions() {
  return useQuery({
    ...vpQueries.envList(),
    select: (data) => [...data.node].sort((a, b) => compareVersionsDesc(a.version, b.version)),
  });
}

/** One version of one component, as targeted by a `vp env` command. */
export interface VpVersionTarget {
  component: VpComponent;
  version: string;
}

/** An installed version and the newer one of its major that replaces it. */
export interface VpVersionUpdate extends VpVersionTarget {
  to: string;
}

export type VpVersionAction = "install" | "update" | "uninstall" | "setDefault" | "unsetDefault";

/** A mutation that refreshes the given vp queries once vp has answered, success or not. */
function useVpMutation<TVariables = void>(
  mutationFn: (variables: TVariables) => Promise<null>,
  queryKey: readonly unknown[] = vpKeys.all,
) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn,
    onSettled: () => queryClient.invalidateQueries({ queryKey }),
  });
}

export function useJsRuntime() {
  const queryClient = useQueryClient();
  const { data: vpStatus } = useVpStatus();
  const { data: vpUpdate } = useVpUpdateCheck();
  const { data: envList } = useVpEnvList();
  const { data: remote, isLoading: remoteLoading, isError: remoteFailed } = useVpEnvListRemote();

  const installVpMutation = useVpMutation(api.installVp);
  const upgradeVpMutation = useVpMutation(api.upgradeVp);
  const removeVpMutation = useVpMutation(api.removeVp);
  const installMutation = useVpMutation(
    ({ component, version }: VpVersionTarget) => api.vpEnvInstall(component, version),
    vpKeys.envList(),
  );
  const updateMutation = useVpMutation(
    ({ component, version, to }: VpVersionUpdate) => api.vpEnvUpdate(component, version, to),
    vpKeys.envList(),
  );
  const uninstallMutation = useVpMutation(
    ({ component, version }: VpVersionTarget) => api.vpEnvUninstall(component, version),
    vpKeys.envList(),
  );
  const setDefaultMutation = useVpMutation(
    ({ component, version }: VpVersionTarget) => api.vpEnvDefault(component, version),
    vpKeys.envList(),
  );
  const unsetDefaultMutation = useVpMutation(
    (component: VpComponent) => api.vpEnvUnsetDefault(component),
    vpKeys.envList(),
  );

  const [isRefreshing, setIsRefreshing] = useState(false);

  const vpMissing = !vpStatus || vpStatus === "Missing";
  const vpVersion = vpStatus && vpStatus !== "Missing" ? vpStatus.Ready.version : null;

  const versionMutations = [
    installMutation,
    updateMutation,
    uninstallMutation,
    setDefaultMutation,
    unsetDefaultMutation,
  ];
  const lifecycleMutations = [installVpMutation, upgradeVpMutation, removeVpMutation];
  const isOperating = [...lifecycleMutations, ...versionMutations].some((m) => m.isPending);

  const mutationError = getFirstMutationError([...lifecycleMutations, ...versionMutations]);
  const error = mutationError ? getErrorMessage(mutationError, "Unknown error") : null;

  const catalog = useMemo(() => buildVpCatalog(envList, remote), [envList, remote]);

  // The row and action currently waiting on vp, so only that row shows busy.
  const pending = useMemo((): { target: VpVersionTarget; action: VpVersionAction } | null => {
    if (installMutation.isPending && installMutation.variables) {
      return { target: installMutation.variables, action: "install" };
    }
    if (updateMutation.isPending && updateMutation.variables) {
      const { component, version } = updateMutation.variables;
      return { target: { component, version }, action: "update" };
    }
    if (uninstallMutation.isPending && uninstallMutation.variables) {
      return { target: uninstallMutation.variables, action: "uninstall" };
    }
    if (setDefaultMutation.isPending && setDefaultMutation.variables) {
      return { target: setDefaultMutation.variables, action: "setDefault" };
    }
    if (unsetDefaultMutation.isPending && unsetDefaultMutation.variables) {
      const component = unsetDefaultMutation.variables;
      const current = catalog[component].find((row) => row.isDefault);
      return current
        ? { target: { component, version: current.version }, action: "unsetDefault" }
        : null;
    }
    return null;
  }, [
    installMutation,
    updateMutation,
    uninstallMutation,
    setDefaultMutation,
    unsetDefaultMutation,
    catalog,
  ]);

  const refresh = async () => {
    for (const mutation of [...lifecycleMutations, ...versionMutations]) {
      if (mutation.isError) mutation.reset();
    }
    setIsRefreshing(true);
    await queryClient.invalidateQueries({ queryKey: vpKeys.all });
    setIsRefreshing(false);
  };

  return {
    vpMissing,
    vpVersion,
    vpUpdateAvailable: vpUpdate?.update_available ?? false,
    vpLatestVersion: vpUpdate?.latest_version ?? null,
    vpInstallPending: installVpMutation.isPending,
    vpUpgradePending: upgradeVpMutation.isPending,
    vpRemovePending: removeVpMutation.isPending,
    catalog,
    remoteLoading,
    remoteFailed,
    pending,
    isRefreshing,
    isOperating,
    error,
    refresh,
    installVp: () => installVpMutation.mutate(),
    upgradeVp: () => upgradeVpMutation.mutate(),
    removeVp: () => removeVpMutation.mutate(),
    install: (target: VpVersionTarget) => installMutation.mutate(target),
    update: (update: VpVersionUpdate) => updateMutation.mutate(update),
    uninstall: (target: VpVersionTarget) => uninstallMutation.mutate(target),
    setDefault: (target: VpVersionTarget) => setDefaultMutation.mutate(target),
    unsetDefault: (component: VpComponent) => unsetDefaultMutation.mutate(component),
  };
}
