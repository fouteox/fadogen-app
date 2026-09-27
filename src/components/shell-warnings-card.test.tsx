import { afterEach, describe, expect, test } from "bun:test";
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { shellKeys } from "@/lib/query-keys";
import { renderWithProviders, testQueryClient } from "@/test/render";
import type { ShellWarning } from "@/types";
import { ShellWarningsCard } from "./shell-warnings-card";

afterEach(() => {
  cleanup();
  clearMocks();
});

const TCSH: ShellWarning = {
  path: "/home/me/.tcshrc",
  line: "set path = ( '/app/shell/bin' $path:q )",
  reason: { kind: "uncoveredShell", shell: "tcsh" },
};

const SYMLINK: ShellWarning = {
  path: "/home/me/.zshrc",
  line: "if [ -r '/app/shell/env' ]; then . '/app/shell/env'; fi",
  reason: { kind: "symlink" },
};

/**
 * The card as the PHP page mounts it, over a backend that keeps the
 * warnings and drops the uncovered shell once told it is done.
 */
async function renderCard(warnings: ShellWarning[]) {
  let owed = warnings;
  mockIPC((cmd) => {
    if (cmd === "get_shell_warnings") return owed;
    if (cmd === "dismiss_uncovered_shell") {
      owed = owed.filter((warning) => warning.reason.kind !== "uncoveredShell");
      return null;
    }
    throw new Error(`unexpected command ${cmd}`);
  });
  const client = testQueryClient();
  client.setQueryData(shellKeys.warnings(), warnings);
  return renderWithProviders(<ShellWarningsCard />, { client });
}

describe("the Terminal card", () => {
  test("is not rendered while nothing is left to the user", async () => {
    const { container } = await renderCard([]);
    expect(container.textContent).toBe("");
  });

  test("shows each line to copy, under the file that takes it", async () => {
    await renderCard([TCSH, SYMLINK]);
    expect(screen.getByText("Terminal")).toBeTruthy();
    for (const warning of [TCSH, SYMLINK]) {
      expect(screen.getByText(warning.line).tagName).toBe("CODE");
      expect(screen.getByText(warning.path ?? "")).toBeTruthy();
    }
  });

  test("offers Done for the uncovered shell only", async () => {
    await renderCard([TCSH, SYMLINK]);
    expect(screen.getAllByRole("button", { name: "Done" })).toHaveLength(1);
  });

  test("goes away once the uncovered shell is done", async () => {
    const { container } = await renderCard([TCSH]);
    fireEvent.click(screen.getByRole("button", { name: "Done" }));
    await waitFor(() => expect(container.textContent).toBe(""));
  });
});
