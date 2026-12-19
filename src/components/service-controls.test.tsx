import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { renderWithProviders } from "@/test/render";
import { ServiceControls } from "./service-controls";

afterEach(() => clearMocks());

test("the service action follows its status and stays disabled during an operation", async () => {
  mockCommands();
  const actions: string[] = [];
  const controls = (running: boolean, busy: boolean) => (
    <ServiceControls
      running={running}
      busy={busy}
      onStart={() => actions.push("start")}
      onStop={() => actions.push("stop")}
    >
      Port 3306
    </ServiceControls>
  );
  const { rerender } = await renderWithProviders(controls(false, false), { language: "fr" });
  fireEvent.click(screen.getByRole("button", { name: "Démarrer" }));
  rerender(controls(true, true));
  expect(screen.getByRole("button", { name: "Arrêter" }).hasAttribute("disabled")).toBe(true);
  rerender(controls(true, false));
  fireEvent.click(screen.getByRole("button", { name: "Arrêter" }));
  expect(actions).toEqual(["start", "stop"]);
});
