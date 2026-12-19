import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { project } from "@/test/project";
import { withRouter } from "@/test/router";
import { renderWithProviders } from "@/test/render";
import { ProjectGo } from "./project-go";

afterEach(() => clearMocks());

test("Go setup runs on request and reports completion for the selected project", async () => {
  const { calls } = mockCommands({ prepareProjectGo: () => null });
  await renderWithProviders(
    withRouter(<ProjectGo project={{ ...project, id: "shop", server: "laravel-go" }} />),
    { language: "en" },
  );
  expect(calls).toHaveLength(0);
  fireEvent.click(screen.getByRole("button", { name: "Prepare Go" }));
  expect(await screen.findByText("Ready")).toBeTruthy();
  expect(calls).toEqual([{ command: "prepareProjectGo", args: { id: "shop" } }]);
});
