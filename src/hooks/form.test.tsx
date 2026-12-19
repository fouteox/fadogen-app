import { afterEach, expect, test } from "bun:test";
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { useAppForm } from "./form";
import { renderWithProviders } from "@/test/render";

afterEach(() => {
  cleanup();
  clearMocks();
});

function Editor({ save, cancel }: { save: () => Promise<void>; cancel: () => void }) {
  const form = useAppForm({ defaultValues: { name: "shop" }, onSubmit: save });
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        void form.handleSubmit();
      }}
    >
      <form.AppForm>
        <form.DialogActions label="Save" loadingLabel="Saving..." onCancel={cancel} />
      </form.AppForm>
    </form>
  );
}

test("dialog actions submit once and block cancellation until the save finishes", async () => {
  mockCommands();
  const pending = Promise.withResolvers<void>();
  let submissions = 0;
  let cancellations = 0;
  await renderWithProviders(
    <Editor
      save={() => {
        submissions++;
        return pending.promise;
      }}
      cancel={() => {
        cancellations++;
      }}
    />,
  );
  const cancel = screen.getByRole("button", { name: "Cancel" });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  const saving = await screen.findByRole("button", { name: "Saving..." });
  expect(saving.hasAttribute("disabled")).toBe(true);
  expect(cancel.hasAttribute("disabled")).toBe(true);
  fireEvent.click(cancel);
  expect(cancellations).toBe(0);
  pending.resolve();
  await waitFor(() => expect(cancel.hasAttribute("disabled")).toBe(false));
  fireEvent.click(cancel);
  expect(cancellations).toBe(1);
  expect(submissions).toBe(1);
});
