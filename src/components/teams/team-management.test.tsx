import { afterEach, expect, test } from "bun:test";
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import {
  createRouter,
  createMemoryHistory,
  createRootRoute,
  RouterContextProvider,
} from "@tanstack/react-router";
import { mockIPC, clearMocks } from "@tauri-apps/api/mocks";
import type { AppError } from "@/bindings";
import { member, team } from "@/test/team";
import { renderWithProviders } from "@/test/render";
import { TeamActionDialog } from "./team-action-dialog";
import { MemberDialog } from "./member-dialog";
import { TeamDialog } from "./team-dialog";
import { RemoveMemberDialog } from "./remove-member-dialog";
afterEach(() => {
  cleanup();
  clearMocks();
});
const button = (name: string | RegExp) => screen.getByRole("button", { name });
const change = (label: string, value: string) =>
  fireEvent.change(screen.getByLabelText(label), { target: { value } });
const denied: AppError = { kind: "notAdmin", message: "Denied", args: {} };

test.each(["Create", "Join"])("the team chooser closes before entering %s", async (action) => {
  mockIPC(() => null);
  const events: string[] = [];
  await renderWithProviders(
    <TeamActionDialog
      open
      onOpenChange={(v) => events.push(String(v))}
      onCreateTeam={() => events.push("Create")}
      onJoinTeam={() => events.push("Join")}
    />,
  );
  fireEvent.click(button(new RegExp("^" + action + " a team")));
  expect(events).toEqual(["false", action]);
});

test("editing a member rejects a blank name, exposes role selection and reports revoked permissions", async () => {
  const calls: unknown[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "update_member") {
      calls.push(args);
      throw denied;
    }
    return null;
  });
  const closed: boolean[] = [];
  await renderWithProviders(
    <MemberDialog open member={member} teamId={team.id} onOpenChange={(v) => closed.push(v)} />,
  );
  change("Name", "   ");
  fireEvent.click(button("Save"));
  expect((await screen.findByRole("alert")).textContent).toBe("This field is required.");
  expect(calls).toHaveLength(0);
  change("Name", "  Robin  ");
  fireEvent.click(button(/^Admin/));
  expect(button(/^Admin/).getAttribute("aria-pressed")).toBe("true");
  fireEvent.click(button(/^Member/));
  expect(button(/^Member/).getAttribute("aria-pressed")).toBe("true");
  fireEvent.click(button(/^Admin/));
  fireEvent.click(button("Save"));
  await screen.findByText("You must be an admin to edit members.");
  expect(calls).toEqual([
    { teamId: team.id, publicKey: member.publicKey, name: "Robin", role: "admin" },
  ]);
  expect(closed).toEqual([]);
  fireEvent.click(button("Cancel"));
  expect(closed).toEqual([false]);
});

test("removal identifies the member, keeps a refusal visible and permits cancellation", async () => {
  const closed: boolean[] = [];
  const calls: unknown[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "remove_member") {
      calls.push(args);
      throw denied;
    }
    return null;
  });
  await renderWithProviders(
    <RemoveMemberDialog
      open
      teamId={team.id}
      member={member}
      onOpenChange={(v) => closed.push(v)}
    />,
  );
  expect(screen.getByRole("dialog").textContent).toContain(member.name);
  fireEvent.click(button("Remove"));
  await screen.findByText("You must be an admin to remove members.");
  expect(calls).toEqual([{ teamId: team.id, publicKey: member.publicKey }]);
  expect(closed).toEqual([]);
  fireEvent.click(button("Cancel"));
  expect(closed).toEqual([false]);
});

test("editing a team validates its trimmed name and preserves both values on failure", async () => {
  const closed: boolean[] = [];
  const calls: unknown[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "update_team") {
      calls.push(args);
      if (calls.length === 1) throw new Error("Offline");
      return { ...team, name: "Atlas", description: "Demo" };
    }
    return null;
  });
  const router = createRouter({ routeTree: createRootRoute(), history: createMemoryHistory() });
  await renderWithProviders(
    <RouterContextProvider router={router}>
      <TeamDialog open team={team} onOpenChange={(v) => closed.push(v)} />
    </RouterContextProvider>,
  );
  change("Name", "  ");
  fireEvent.click(button("Save"));
  expect((await screen.findByRole("alert")).textContent).toBe("This field is required.");
  expect(calls.length).toBe(0);
  change("Name", "Atlas");
  change("Description", "Demo");
  fireEvent.click(button("Save"));
  await screen.findByText("Offline");
  expect((screen.getByLabelText("Description") as HTMLInputElement).value).toBe("Demo");
  expect(closed).toEqual([]);
  fireEvent.click(button("Save"));
  await waitFor(() => expect(closed).toEqual([false]));
  expect(calls).toEqual(Array(2).fill({ id: team.id, name: "Atlas", description: "Demo" }));
});
