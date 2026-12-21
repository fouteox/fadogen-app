import { useState } from "react";
import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { renderWithProviders } from "@/test/render";
import type { VpPageComponent } from "@/lib/vp-catalog";
import { ComponentTabs } from "./component-tabs";
afterEach(() => clearMocks());
function Sample() {
  const [selected, setSelected] = useState<VpPageComponent>("node");
  return (
    <ComponentTabs
      catalog={{ node: [], npm: [], pnpm: [], yarn: [], bun: [] }}
      selected={selected}
      onSelect={setSelected}
    />
  );
}
test("JavaScript tabs have one tab stop and follow horizontal navigation", async () => {
  mockCommands();
  await renderWithProviders(<Sample />);
  const tabs = screen.getAllByRole("tab");
  expect(tabs.map((tab) => tab.tabIndex)).toEqual([0, -1, -1, -1]);
  tabs[0].focus();
  for (const [key, index] of [
    ["ArrowLeft", 3],
    ["Home", 0],
    ["End", 3],
    ["ArrowRight", 0],
    ["ArrowRight", 1],
  ] as const) {
    fireEvent.keyDown(document.activeElement!, { key });
    expect(document.activeElement === tabs[index]).toBe(true);
    expect(tabs[index].getAttribute("aria-selected")).toBe("true");
    expect(tabs.filter((tab) => tab.tabIndex === 0).length).toBe(1);
  }
});
