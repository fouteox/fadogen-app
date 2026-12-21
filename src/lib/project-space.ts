import type { ProjectSpace } from "./project-workspace";

// A failed write must also take precedence over a stale value still on disk.
const unsaved = new Map<string, ProjectSpace>();

export function readProjectSpace(id: string): ProjectSpace {
  const pending = unsaved.get(id);
  if (pending) return pending;
  try {
    if (localStorage.getItem("project-space:" + id) === "production") return "production";
  } catch {
    // WebView storage may be unavailable.
  }
  return "development";
}

export function saveProjectSpace(id: string, space: ProjectSpace) {
  try {
    localStorage.setItem("project-space:" + id, space);
    unsaved.delete(id);
  } catch {
    unsaved.set(id, space);
  }
}
