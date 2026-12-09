import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { modeKeys, projectKeys } from "@/lib/query-keys";
import { projectQueries } from "@/lib/queries/projects";
import { nativeOctanePollInterval, readsNativeOctane } from "@/lib/native-octane";
import type {
  CreateLaravelProjectRequest,
  CreateSymfonyProjectRequest,
  DevMode,
  Project,
} from "@/types";

export function useProjects() {
  return useQuery(projectQueries.list());
}

export function useProject(id: string) {
  return useQuery(projectQueries.detail(id));
}

export function useUpdateProject() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({ id, phpVersion }: { id: string; phpVersion?: string }) =>
      api.updateProject(id, phpVersion),
    onSuccess: (updated) => {
      queryClient.setQueryData<Project[]>(projectKeys.list(), (old) =>
        old?.map((p) => (p.id === updated.id ? updated : p)),
      );
      queryClient.setQueryData(projectKeys.detail(updated.id), updated);
    },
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
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({ id, octane }: { id: string; octane: boolean }) =>
      api.setProjectOctane(id, octane),
    onSuccess: (updated) => {
      queryClient.setQueryData<Project[]>(projectKeys.list(), (old) =>
        old?.map((p) => (p.id === updated.id ? updated : p)),
      );
      queryClient.setQueryData(projectKeys.detail(updated.id), updated);
    },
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
 * The native Octane server of a project in the Native mode, polled while
 * there is one to watch: no event fires when it exits.
 */
export function useNativeOctaneState(id: string, mode: DevMode) {
  return useQuery({
    ...projectQueries.nativeOctane(id),
    enabled: readsNativeOctane(mode),
    refetchInterval: (query) => nativeOctanePollInterval(query.state.data),
  });
}

/** Starts a project's native Octane server again, after it exited or failed to start. */
export function useRestartNativeOctane() {
  const queryClient = useQueryClient();

  return useMutation({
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

export function useSetSharingPassword() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({ projectId, enabled }: { projectId: string; enabled: boolean }) =>
      api.setSharingPassword(projectId, enabled),
    onSuccess: (_data, { projectId }) => {
      queryClient.invalidateQueries({ queryKey: projectKeys.list() });
      queryClient.invalidateQueries({ queryKey: projectKeys.detail(projectId) });
    },
  });
}
