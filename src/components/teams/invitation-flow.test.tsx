import { afterEach, expect, test } from "bun:test";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import {
  events,
  mockCommands,
  type CreatedInvitation,
  type InviteJoinRequest,
  type AppError,
} from "@/bindings";
import { mockPlugins } from "@/test/plugins";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { member } from "@/test/team";
import { SETTINGS } from "@/test/settings";
import { settingsKeys } from "@/lib/query-keys";
import { InviteDialog } from "./invite-dialog";
import { JoinTeamDialog } from "./join-team-dialog";

afterEach(() => {
  cleanup();
  clearMocks();
});
const invitation: CreatedInvitation = { code: "example-invite", inviteId: "demo", timeoutSecs: 60 };
const request: InviteJoinRequest = {
  inviteId: "demo",
  displayName: "Camille",
  agePublicKey: "demo-key",
  timeoutSecs: 60,
};
const button = (name: string) => screen.getByRole("button", { name });

async function admin() {
  const closed: boolean[] = [];
  await renderWithProviders(
    <InviteDialog open teamId="studio" onOpenChange={(v) => closed.push(v)} />,
  );
  fireEvent.click(button("Generate invitation code"));
  return closed;
}

test("expired invitations cannot be copied and can be replaced without closing the dialog", async () => {
  let attempts = 0;
  const { calls } = mockCommands({
    createInvitation: () =>
      ++attempts === 1
        ? { ...invitation, timeoutSecs: 0 }
        : { ...invitation, inviteId: "second", code: "fresh" },
    cancelInvitation: () => null,
  });
  const closed = await admin();
  await screen.findByText("Invitation expired. Please generate a new one.");
  expect(screen.queryByRole("button", { name: "Copy" }) === null).toBe(true);
  fireEvent.click(button("Generate invitation code"));
  const input = (await screen.findByRole("textbox", {
    name: "Invitation code",
  })) as HTMLInputElement;
  expect(input.value).toBe("fresh");
  expect(input.readOnly).toBe(true);
  expect(closed).toEqual([]);
  await act(async () => events.inviteJoinRequestReceived.emit(request));
  expect(screen.queryByText(/Camille/) === null).toBe(true);
  fireEvent.click(button("Cancel"));
  await waitFor(() =>
    expect(calls).toContainEqual({ command: "cancelInvitation", args: { inviteId: "second" } }),
  );
  expect(closed).toEqual([false]);
});

test("an invitation whose device left is over, before or after its request", async () => {
  for (const requested of [false, true]) {
    mockCommands({ createInvitation: () => invitation });
    await admin();
    await screen.findByRole("textbox", { name: "Invitation code" });
    if (requested) {
      await act(async () => events.inviteJoinRequestReceived.emit(request));
      await screen.findByText(/Camille wants/);
    }
    await act(async () => events.inviteAbandoned.emit({ inviteId: "another" }));
    expect(screen.queryByRole("alert") === null).toBe(true);
    await act(async () => events.inviteAbandoned.emit({ inviteId: "demo" }));
    expect((await screen.findByRole("alert")).textContent).toBe(
      "The device that used this invitation left. Please generate a new one.",
    );
    expect(screen.queryByRole("button", { name: "Verify" }) === null).toBe(true);
    expect(button("Generate invitation code").hasAttribute("disabled")).toBe(false);
    cleanup();
  }
});

test("a matching request switches to verification and acceptance closes without cancellation", async () => {
  const { calls } = mockCommands({
    createInvitation: () => invitation,
    confirmInvitation: () => member,
  });
  const closed = await admin();
  await screen.findByRole("textbox", { name: "Invitation code" });
  fireEvent.click(button("Copy"));
  await screen.findByRole("button", { name: "Copied!" });
  expect(await navigator.clipboard.readText()).toBe(invitation.code);
  await act(async () => events.inviteJoinRequestReceived.emit(request));
  await screen.findByText(/Camille wants/);
  expect(button("Verify").hasAttribute("disabled")).toBe(true);
  const slots = Array.from({ length: 6 }, (_, i) =>
    screen.getByRole("textbox", { name: new RegExp("Character " + (i + 1) + " of 6") }),
  );
  for (const [i, slot] of slots.entries())
    fireEvent.change(slot, { target: { value: String(i + 1) } });
  const accepted = [
    { command: "createInvitation", args: { teamId: "studio" } },
    { command: "confirmInvitation", args: { inviteId: "demo", code: "123456" } },
  ];
  await waitFor(() => expect(calls).toEqual(accepted));
  const close = await screen.findByRole("button", { name: "Close" });
  expect(screen.getByRole("status").textContent).toContain("Tell them you accepted their code");
  fireEvent.click(close);
  expect(closed).toEqual([false]);
  expect(calls).toEqual(accepted);
});

async function joiner(confirmJoin: () => string = () => "studio") {
  const pending = Promise.withResolvers<string>();
  const { calls } = mockCommands({
    joinTeam: () => pending.promise,
    confirmJoin,
    selectTeam: () => null,
  });
  const client = testQueryClient();
  client.setQueryData(settingsKeys.all, SETTINGS);
  const closed: boolean[] = [];
  await renderWithProviders(<JoinTeamDialog open onOpenChange={(v) => closed.push(v)} />, {
    client,
  });
  const field = screen.getByRole("textbox", { name: /Invitation code/ });
  fireEvent.change(field, { target: { value: "  example-invite  " } });
  expect(button("Join").hasAttribute("disabled")).toBe(true);
  expect(screen.getByRole("alert").textContent).toContain("profile name");
  await act(async () => {
    client.setQueryData(settingsKeys.all, { ...SETTINGS, userName: "Camille" });
  });
  await waitFor(() => expect(button("Join").hasAttribute("disabled")).toBe(false));
  fireEvent.click(button("Join"));
  await waitFor(() =>
    expect(calls).toEqual([
      { command: "joinTeam", args: { inviteCode: "example-invite", displayName: "Camille" } },
    ]),
  );
  expect(button("Cancel").hasAttribute("disabled")).toBe(true);
  await act(async () => events.inviteVerificationCode.emit({ code: "123456", timeoutSecs: 60 }));
  await screen.findByText("123456");
  return { calls, closed, pending };
}

test("a received team is joined once the admin is said to have accepted the code", async () => {
  const { calls, closed, pending } = await joiner();
  await act(async () => pending.resolve("offer"));
  // The code stays in sight, and nothing is joined yet.
  const accepted = await screen.findByRole("button", { name: "The admin accepted my code" });
  expect(screen.getByText("123456").textContent).toBe("123456");
  expect(calls.length).toBe(1);

  fireEvent.click(accepted);
  fireEvent.click(await screen.findByRole("button", { name: "Close" }));
  await waitFor(() =>
    expect(calls.slice(1)).toEqual([
      { command: "confirmJoin", args: { offerId: "offer" } },
      { command: "selectTeam", args: { id: "studio" } },
    ]),
  );
  expect(closed).toEqual([false]);
});

test("a received team the admin knows nothing about is never joined", async () => {
  const { calls, closed, pending } = await joiner();
  await act(async () => pending.resolve("offer"));
  await screen.findByRole("button", { name: "The admin accepted my code" });
  fireEvent.click(button("Cancel"));
  expect(closed).toEqual([false]);
  expect(calls.length).toBe(1);
});

test("a team that cannot be joined returns to the invitation with the reason", async () => {
  const { pending } = await joiner(() => {
    throw new Error("Unreadable team");
  });
  mockPlugins({ "plugin:log|log": () => {} });
  await act(async () => pending.resolve("offer"));
  fireEvent.click(await screen.findByRole("button", { name: "The admin accepted my code" }));
  expect((await screen.findByRole("alert")).textContent).toBe("Unreadable team");
  expect(button("Join").hasAttribute("disabled")).toBe(false);
});

test("a refusal keeps the reason and the editable invitation", async () => {
  const { pending } = await joiner();
  mockPlugins({ "plugin:log|log": () => {} });
  await act(async () => {
    await events.inviteJoinRejected.emit({ reason: "Request declined" });
    pending.reject(new Error("Generic failure"));
  });
  await waitFor(() => expect(button("Cancel").hasAttribute("disabled")).toBe(false));
  expect(screen.getByRole("alert").textContent).toBe("Request declined");
  expect((screen.getByRole("textbox") as HTMLInputElement).value).toBe("  example-invite  ");
});

test("incorrect digits clear the slots, a temporary failure allows manual verification", async () => {
  const codes: { inviteId: string; code: string }[] = [];
  const mismatch: AppError = {
    kind: "invitationError",
    message: "Invitation error: {{detail}}",
    args: { detail: "Verification code mismatch" },
  };
  mockCommands({
    createInvitation: () => invitation,
    confirmInvitation: (args) => {
      codes.push(args);
      if (codes.length === 1) throw mismatch;
      if (codes.length === 2) throw new Error("Offline");
      return member;
    },
  });
  mockPlugins({ "plugin:log|log": () => {} });
  await admin();
  await screen.findByRole("textbox", { name: "Invitation code" });
  await act(async () => events.inviteJoinRequestReceived.emit(request));
  const first = (await screen.findByRole("textbox", { name: /Character 1/ })) as HTMLInputElement;
  fireEvent.change(first, { target: { value: "123456" } });
  expect((await screen.findByRole("alert")).textContent).toBe("Code incorrect, try again.");
  expect(first.value).toBe("");
  expect(button("Verify").hasAttribute("disabled")).toBe(true);
  fireEvent.change(first, { target: { value: "654321" } });
  await screen.findByText("Offline");
  fireEvent.click(button("Verify"));
  await screen.findByRole("button", { name: "Close" });
  expect(codes).toEqual(["123456", "654321", "654321"].map((code) => ({ inviteId: "demo", code })));
});
