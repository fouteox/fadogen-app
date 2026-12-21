import type { ProjectListEntry_Serialize, RustAction } from "@/bindings";
import {
  useIsMutating,
  useMutation,
  useMutationState,
  useQuery,
  useQueryClient,
  type MutationState,
} from "@tanstack/react-query";
import * as api from "@/lib/api";
import { modeKeys, projectKeys, tunnelKeys } from "@/lib/query-keys";
import { projectQueries } from "@/lib/queries/projects";
import { setupKey, type Language } from "@/lib/toolchains";
import { nativeOctanePollInterval } from "@/lib/native-octane";
import type {
  CreateLaravelProjectRequest,
  CreateSymfonyProjectRequest,
  ManualProcess,
  Project,
} from "@/types";

export function useProjects() {
  return useQuery(projectQueries.list());
}

export function useProject(id: string) {
  return useQuery(projectQueries.detail(id));
}

function useUpdateProjectCache() {
  const queryClient = useQueryClient();
  return (updated: Project) => {
    // A detail response lacks the folder classification. Retain the last
    // snapshot until the list can read any changed files or settings.
    queryClient.setQueryData<ProjectListEntry_Serialize[]>(projectKeys.list(), (old) =>
      old?.map((p) => (p.id === updated.id ? { ...p, ...updated } : p)),
    );
    void queryClient.invalidateQueries({ queryKey: projectKeys.list() });
    queryClient.setQueryData(projectKeys.detail(updated.id), updated);
  };
}

export function useCompiler(language: Language) {
  return useQuery({
    networkMode: "always",
    queryKey: setupKey(language),
    queryFn: () => api.getCompiler(language),
  });
}

// A missing toolchain can require a download. Let Tauri report any failure
// now instead of queuing an install for the next network connection.
// A download can outlive its page. Restore the last setup result when the user returns.
function useSetup<T, Action = void>(
  language: Language,
  id: string,
  mutationFn: (action: Action) => Promise<T>,
) {
  const mutationKey = [...setupKey(language), id];
  const client = useQueryClient();
  const { mutate } = useMutation({
    networkMode: "always",
    mutationKey,
    mutationFn,
    onSettled: () => {
      void client.invalidateQueries({ queryKey: setupKey(language) });
    },
  });
  const latest = useMutationState<MutationState<T>>({ filters: { mutationKey } }).at(-1);
  return { mutate, status: latest?.status ?? "idle", data: latest?.data, error: latest?.error };
}

export function usePrepareProjectGo(id: string) {
  return useSetup("go", id, () => api.prepareProjectGo(id));
}

export function usePrepareProjectRust(id: string) {
  return useSetup("rust", id, (action: RustAction) => api.prepareProjectRust(id, action));
}

export function useDetectProjectServer() {
  const updateCache = useUpdateProjectCache();
  return useMutation({
    networkMode: "always",
    mutationFn: api.detectProjectServer,
    onSuccess: updateCache,
  });
}

export function useUpdateProject() {
  const updateCache = useUpdateProjectCache();
  const queryClient = useQueryClient();

  return useMutation({
    networkMode: "always",
    mutationFn: ({ id, phpVersion }: { id: string; phpVersion?: string }) =>
      api.updateProject(id, phpVersion),
    onSuccess: updateCache,
    // A reconciliation failure after the version was persisted still
    // returns an error: the row and .tool-versions have advanced, so
    // refetch instead of keeping the pre-update version in cache.
    onError: () => {
      queryClient.invalidateQueries({ queryKey: projectKeys.all });
    },
  });
}

/**
 * Sets the project's Octane opt-in. The backend also redeposits the
 * recorded pod so its command follows the flag: the mode status and the
 * per-project switch states are refreshed alongside the project caches.
 */
export function useSetProjectOctane() {
  const updateCache = useUpdateProjectCache();
  const queryClient = useQueryClient();

  return useMutation({
    networkMode: "always",
    mutationFn: ({ id, octane }: { id: string; octane: boolean }) =>
      api.setProjectOctane(id, octane),
    onSuccess: updateCache,
    // The flag can be persisted even when the redeposit fails: refetch
    // instead of keeping the pre-update flag in cache.
    onError: () => {
      queryClient.invalidateQueries({ queryKey: projectKeys.all });
    },
    // In the Native mode the gesture also starts or stops the project's own
    // Octane server (ADR 0028), whether or not it succeeded.
    onSettled: (_data, _error, { id }) => {
      queryClient.invalidateQueries({ queryKey: modeKeys.all });
      queryClient.invalidateQueries({ queryKey: projectKeys.nativeOctane(id) });
    },
  });
}

/**
 * The native Octane server of a project, polled while there is one to
 * watch: no event fires when it exits. It is read in every mode, so that a
 * gesture made while the project is in its pod refreshes it: the backend
 * answers `off` there, which is not polled.
 */
export function useNativeOctaneState(id: string) {
  return useQuery({
    ...projectQueries.nativeOctane(id),
    refetchInterval: (query) => nativeOctanePollInterval(query.state.data),
  });
}

/** Starts a project's native Octane server again, after it exited or failed to start. */
export function useRestartNativeOctane() {
  const queryClient = useQueryClient();

  return useMutation({
    networkMode: "always",
    mutationFn: (id: string) => api.restartNativeOctaneServer(id),
    onSuccess: (state, id) => {
      queryClient.setQueryData(projectKeys.nativeOctane(id), state);
    },
    // A failed start leaves the server exited with its output: read it.
    onError: (_error, id) => {
      queryClient.invalidateQueries({ queryKey: projectKeys.nativeOctane(id) });
    },
  });
}

export function useCreateLaravelCliProject() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: api.createLaravelCliProject,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: projectKeys.all });
    },
  });
}

export function useCreateLaravelProject() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (request: CreateLaravelProjectRequest) => api.createLaravelProject(request),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: projectKeys.all });
    },
  });
}

export function useCreateSymfonyProject() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (request: CreateSymfonyProjectRequest) => api.createSymfonyProject(request),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: projectKeys.all });
    },
  });
}

export function useSetSharingPassword(projectId: string, onError: (error: unknown) => void) {
  const queryClient = useQueryClient();
  const mutationKey = tunnelKeys.password(projectId);
  const isPending = useIsMutating({ mutationKey }) > 0;
  const { mutate } = useMutation({
    networkMode: "always",
    mutationKey,
    mutationFn: (enabled: boolean) => api.setSharingPassword(projectId, enabled),
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: projectKeys.list() }),
        queryClient.invalidateQueries({
          queryKey: projectKeys.detail(projectId),
          refetchType: "all",
        }),
      ]),
    onError,
  });
  // A second click can arrive before the controls render as disabled.
  function change(enabled: boolean) {
    if (!queryClient.isMutating({ mutationKey })) mutate(enabled);
  }
  return { isPending, change };
}

export function useProjectActivity(enabled: boolean) {
  return useQuery({
    networkMode: "always",
    queryKey: projectKeys.activity(),
    queryFn: api.projectActivity,
    enabled,
    refetchInterval: 2000,
  });
}

export function useProjectProxyNotice(id: string) {
  return useQuery({
    networkMode: "always",
    queryKey: projectKeys.proxyNotice(id),
    queryFn: () => api.projectProxyNotice(id),
    staleTime: 0,
  });
}

export function useProjectProcesses(id: string) {
  return useQuery({
    networkMode: "always",
    queryKey: projectKeys.processes(id),
    queryFn: () => api.projectProcesses(id),
    refetchInterval: 2000,
  });
}

export function useProcessAction(id: string) {
  const client = useQueryClient();
  return useMutation({
    networkMode: "always",
    mutationKey: projectKeys.processes(id),
    mutationFn: ({ start, name }: { start: boolean; name: string | null }) =>
      api.changeProcess(id, start, name),
    onSettled: () =>
      Promise.all([
        client.invalidateQueries({ queryKey: projectKeys.processes(id) }),
        client.invalidateQueries({ queryKey: projectKeys.activity() }),
      ]),
  });
}

export function useManualProcesses(id: string) {
  return useQuery({
    networkMode: "always",
    queryKey: projectKeys.manual(id),
    queryFn: () => api.manualProcesses(id),
  });
}

type ProcessEdit = { previous: string | null; process: ManualProcess } | { remove: string };

export function useEditProcess(id: string) {
  const client = useQueryClient();
  return useMutation({
    networkMode: "always",
    mutationKey: projectKeys.manual(id),
    mutationFn: (edit: ProcessEdit) =>
      "remove" in edit
        ? api.removeProjectProcess(id, edit.remove)
        : api.saveProjectProcess(id, edit.previous, edit.process),
    onSuccess: () => client.invalidateQueries({ queryKey: projectKeys.all }),
  });
}
