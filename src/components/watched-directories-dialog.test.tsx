import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { AppError, WatchedDirectory } from "@/bindings";
import { watchedDirectoryKeys } from "@/lib/query-keys";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { WatchedDirectoriesDialog } from "./watched-directories-dialog";

afterEach(() => clearMocks());

test("folder cancellation is silent, failures can be retried and removal targets only the watched row", async () => {
  const folder: WatchedDirectory = { id: "work", path: "/example/work", created_at: "" };
  const cancel: AppError = {
    kind: "watcherError",
    args: { detail: "No folder selected" },
    message: "Directory watcher error: {{detail}}",
  };
  let picks = 0,
    closed = false;
  const removals: unknown[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "pick_and_watch_directory") {
      if (++picks === 1) throw cancel;
      if (picks === 2) throw new Error("picker unavailable");
      return folder;
    }
    if (cmd === "plugin:opener|reveal_item_in_dir") throw new Error("offline");
    if (cmd === "remove_watched_directory") {
      removals.push(args);
      if (removals.length === 1) throw new Error("offline");
    }
    if (cmd === "list_watched_directories") return removals.length === 1 ? [folder] : [];
    return null;
  });
  const client = testQueryClient();
  client.setQueryData(watchedDirectoryKeys.list(), []);
  await renderWithProviders(
    <WatchedDirectoriesDialog
      open
      onOpenChange={(v) => {
        closed = !v;
      }}
    />,
    { client },
  );
  const click = (name: string | RegExp) => fireEvent.click(screen.getByRole("button", { name }));
  click("Add Directory");
  await waitFor(() => expect(picks).toBe(1));
  await screen.findByRole("button", { name: "Add Directory" });
  expect(screen.queryByRole("alert") === null).toBe(true);
  click("Add Directory");
  await screen.findByText("picker unavailable");
  click("Add Directory");
  await screen.findByText(folder.path);
  expect(screen.queryByRole("alert") === null).toBe(true);
  click(/Open in file explorer .*work/);
  await screen.findByText("Failed to open folder");
  click(/Remove Watched Directory .*work/);
  click("Cancel");
  await waitFor(() => expect(screen.queryByRole("button", { name: "Cancel" }) === null).toBe(true));
  expect(removals.length).toBe(0);
  click(/Remove Watched Directory .*work/);
  click("Remove");
  await screen.findByText("Failed to remove directory");
  click("Remove");
  await screen.findByText("No watched directories");
  expect(removals).toEqual([{ id: "work" }, { id: "work" }]);
  click("Close");
  expect(closed).toBe(true);
});
