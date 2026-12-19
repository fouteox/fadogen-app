import { afterEach, expect, test } from "bun:test";
import { screen, fireEvent, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { siteQuery } from "@/lib/queries/deployment";
import { linked, deployed, workflowFixture } from "@/test/production";
import { server } from "@/test/server";
import { team } from "@/test/team";
import { ProductionSite } from "./production-site";

afterEach(() => clearMocks());

test("a failed workflow leaves the deployed version visible until the server confirms its removal", async () => {
  const client = testQueryClient();
  const key = siteQuery(team.id, server.id).queryKey;
  client.setQueryData(key, [deployed]);
  mockCommands();
  await renderWithProviders(
    <ProductionSite
      server={server}
      teamId={team.id}
      site={linked}
      workflow={workflowFixture("failed")}
    />,
    { client },
  );
  screen.getByText("Still serving");
  screen.getByTitle(deployed.image);
  screen.getByText("Deployment failed");
  client.setQueryData(key, [{ ...deployed, active: "removing" }]);
  await waitFor(() => expect(screen.queryByText("Deployment failed") === null).toBe(true));
  expect(screen.queryByRole("button", { name: "Open site" })).toBeNull();
});

test("an unreachable server offers a fresh observation without inventing a first deployment", async () => {
  const client = testQueryClient();
  let reads = 0;
  mockCommands({
    listHttpSites: () => {
      if (++reads === 1) throw new Error("offline");
      return [deployed];
    },
  });
  await renderWithProviders(<ProductionSite server={server} teamId={team.id} site={linked} />, {
    client,
  });
  await screen.findByText("Server status unavailable");
  expect(screen.queryByText("Not deployed yet.")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Refresh" }));
  await screen.findByTitle(deployed.image);
  expect(reads).toBe(2);
});
