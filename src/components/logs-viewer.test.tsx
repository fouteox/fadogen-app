import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { renderWithProviders } from "@/test/render";
import { LogsViewer } from "./logs-viewer";

afterEach(() => clearMocks());

test("a batch of lines follows the bottom until the reader scrolls up", async () => {
  mockCommands();
  const viewer = (logs: string[]) => <LogsViewer logs={logs} onClear={() => {}} />;
  const { rerender } = await renderWithProviders(viewer([]));
  const region = screen.getByRole("region", { name: "Logs" });
  expect(screen.getByTitle("Clear logs").hasAttribute("disabled")).toBe(true);
  Object.defineProperties(region, {
    scrollHeight: { value: 400 },
    clientHeight: { value: 100 },
  });
  rerender(viewer(["one", "two"]));
  expect(region.scrollTop).toBeGreaterThan(0);
  region.scrollTop = 90;
  fireEvent.scroll(region);
  rerender(viewer(["one", "two", "three"]));
  expect(region.scrollTop).toBe(90);
  expect(screen.getByTitle("Clear logs").hasAttribute("disabled")).toBe(false);
});

test("returning to a process restores only its own reading offset", async () => {
  mockCommands();
  const offsets = new Map<string, number>();
  const panel = (name: string, key = name) => (
    <LogsViewer key={key} position={{ name, offsets }} logs={["one", "two"]} />
  );
  const { rerender } = await renderWithProviders(panel("server"));
  const region = screen.getByRole("region");
  Object.defineProperties(region, { scrollHeight: { value: 400 }, clientHeight: { value: 100 } });
  region.scrollTop = 70;
  fireEvent.scroll(region);
  rerender(panel("queue"));
  expect(screen.getByRole("region").scrollTop).toBe(0);
  Object.defineProperties(screen.getByRole("region"), {
    scrollHeight: { value: 400 },
    clientHeight: { value: 100 },
  });
  rerender(panel("server", "queue"));
  expect(screen.getByRole("region").scrollTop).toBe(70);
});
