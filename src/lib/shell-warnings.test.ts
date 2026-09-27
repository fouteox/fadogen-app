import { describe, expect, test } from "bun:test";
import { testI18n } from "@/test/render";
import type { ShellWarning } from "@/types";
import { shellWarningNotice } from "./shell-warnings";

const TCSH: ShellWarning = {
  path: "/home/me/.tcshrc",
  line: "set path = ( '/app/shell/bin' $path:q )",
  reason: { kind: "uncoveredShell", shell: "tcsh" },
};

const UNKNOWN_SHELL: ShellWarning = {
  path: null,
  line: "/app/shell/bin",
  reason: { kind: "uncoveredShell", shell: "oil" },
};

const SYMLINK: ShellWarning = {
  path: "/home/me/.zshrc",
  line: "if [ -r '/app/shell/env' ]; then . '/app/shell/env'; fi",
  reason: { kind: "symlink" },
};

const UNWRITABLE: ShellWarning = {
  ...SYMLINK,
  reason: { kind: "unwritable", detail: "Permission denied (os error 13)" },
};

const NU: ShellWarning = {
  path: "/home/me/.config/nushell/config.nu",
  line: "use std/util \"path add\"; path add '/app/shell/bin'",
  reason: { kind: "nuUnanswered" },
};

async function notice(warning: ShellWarning, language = "en") {
  const i18n = await testI18n(language);
  return shellWarningNotice(i18n.t.bind(i18n), warning);
}

describe("the notice of a startup file left to the user", () => {
  test.each([
    ["en", TCSH, "tcsh"],
    ["fr", TCSH, "tcsh"],
    ["en", SYMLINK, "symlink"],
    ["fr", SYMLINK, "lien symbolique"],
    ["en", NU, "nu"],
    ["fr", NU, "nu"],
  ])("says why in %s", async (language, warning, fragment) => {
    expect((await notice(warning, language)).message).toContain(fragment);
  });

  test("carries the file and the exact line to copy", async () => {
    const shown = await notice(SYMLINK);
    expect(shown.path).toBe("/home/me/.zshrc");
    expect(shown.line).toBe(SYMLINK.line);
  });

  test("names the shell and asks for the directory when the shell is unknown", async () => {
    const shown = await notice(UNKNOWN_SHELL);
    expect(shown.message).toContain("oil");
    expect(shown.path).toBeNull();
    expect(shown.line).toBe("/app/shell/bin");
  });

  test("shows what the system said when the file could not be written", async () => {
    expect((await notice(UNWRITABLE)).detail).toBe("Permission denied (os error 13)");
    expect((await notice(SYMLINK)).detail).toBeNull();
  });

  test("offers Done for an uncovered shell only", async () => {
    expect((await notice(TCSH)).dismissable).toBe(true);
    expect((await notice(UNKNOWN_SHELL)).dismissable).toBe(true);
    expect((await notice(SYMLINK)).dismissable).toBe(false);
    expect((await notice(NU)).dismissable).toBe(false);
  });
});
