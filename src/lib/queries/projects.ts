import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { projectKeys } from "@/lib/query-keys";

// The route loaders read local data through Tauri IPC even when the WebView
// reports no network. A paused loader would block the whole project screen.
export const projectQueries = {
  list: () =>
    queryOptions({
      networkMode: "always",
      queryKey: projectKeys.list(),
      queryFn: () => api.listProjects(),
    }),
  detail: (id: string) =>
    queryOptions({
      networkMode: "always",
      queryKey: projectKeys.detail(id),
      queryFn: () => api.getProject(id),
      enabled: id.length > 0,
    }),
  nativeOctane: (id: string) =>
    queryOptions({
      networkMode: "always",
      queryKey: projectKeys.nativeOctane(id),
      queryFn: () => api.getNativeOctaneState(id),
    }),
};
