import { afterEach, expect, test } from "bun:test";
import { screen, fireEvent, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { renderWithProviders } from "@/test/render";
import { ConfirmDeleteDialog } from "./confirm-delete-dialog";
afterEach(() => clearMocks());
test("cancel gets focus before optional data removal and Escape waits for a pending operation", async () => {
  mockCommands();
  const changes: boolean[] = [];
  let attempts = 0;
  const dialog = (isLoading: boolean, error?: string) => (
    <ConfirmDeleteDialog
      open
      title="Remove"
      description="Test database"
      itemLabel="Atlas"
      isLoading={isLoading}
      error={error}
      onOpenChange={(open) => changes.push(open)}
      onConfirm={() => {
        attempts++;
      }}
    >
      <label>
        <input type="checkbox" />
        Delete data
      </label>
    </ConfirmDeleteDialog>
  );
  const { rerender } = await renderWithProviders(dialog(false));
  const cancel = screen.getByRole("button", { name: "Cancel" });
  await waitFor(() => expect(document.activeElement === cancel).toBe(true));
  fireEvent.click(screen.getByRole("button", { name: "Remove" }));
  rerender(dialog(true));
  expect(cancel.hasAttribute("disabled")).toBe(true);
  fireEvent.keyDown(cancel, { key: "Escape" });
  expect(changes).toEqual([]);
  rerender(dialog(false, "Offline"));
  expect(screen.getByRole("alert").textContent).toBe("Offline");
  expect((screen.getByRole("checkbox") as HTMLInputElement).checked).toBe(false);
  fireEvent.click(screen.getByRole("button", { name: "Remove" }));
  expect(attempts).toBe(2);
  fireEvent.click(cancel);
  expect(changes).toEqual([false]);
});
