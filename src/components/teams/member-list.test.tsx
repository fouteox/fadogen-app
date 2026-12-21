import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { renderWithProviders } from "@/test/render";
import type { TeamMember } from "@/types";
import { MemberList } from "./member-list";

afterEach(() => clearMocks());

const member: TeamMember = {
  publicKey: "test-key",
  name: "Camille",
  role: "member",
  addedAt: "2026-01-01T10:00:00Z",
  signingIdentity: "",
};

test("member management identifies its target and waits for the current identity", async () => {
  mockCommands();
  const removed: string[] = [];
  const list = (isAdmin: boolean, currentUserPublicKey?: string) => (
    <MemberList
      members={[member]}
      isAdmin={isAdmin}
      currentUserPublicKey={currentUserPublicKey}
      onUpdateRole={() => {}}
      onRemoveMember={(key) => removed.push(key)}
    />
  );
  const { rerender } = await renderWithProviders(list(true));
  expect(screen.queryAllByRole("button")).toHaveLength(0);
  rerender(list(true, member.publicKey));
  expect(screen.queryAllByRole("button")).toHaveLength(0);
  rerender(list(false, "other"));
  expect(screen.getByText("Member")).toBeTruthy();
  expect(screen.queryAllByRole("button")).toHaveLength(0);
  rerender(list(true, "other"));
  expect(screen.getByRole("button", { name: "Role, Camille, Member" })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Remove member Camille" }));
  expect(removed).toEqual([member.publicKey]);
});
