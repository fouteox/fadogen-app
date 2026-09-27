import type { TFunction } from "i18next";
import type { ShellWarning } from "@/types";

/** What the Terminal card shows of one startup file left to the user. */
export interface ShellWarningNotice {
  message: string;
  /** The file that takes the line, null when the shell's files are unknown. */
  path: string | null;
  /** The exact line to copy, or the directory to put first on PATH. */
  line: string;
  /** What the system said about the file, null when it said nothing. */
  detail: string | null;
  /**
   * Whether the user says when it is done: an uncovered shell may take the
   * line in another file or another form, which the app cannot recognize.
   */
  dismissable: boolean;
}

/** One notice per warning the shell integration left. */
export function shellWarningNotice(t: TFunction, warning: ShellWarning): ShellWarningNotice {
  const { path, line, reason } = warning;
  const notice = { path, line, detail: null, dismissable: false };
  switch (reason.kind) {
    case "uncoveredShell":
      return {
        ...notice,
        dismissable: true,
        message:
          path === null
            ? t(
                "Fadogen does not know the startup files of {{shell}}, your login shell. Put this directory first on your PATH yourself:",
                { shell: reason.shell },
              )
            : t(
                "Fadogen does not write the startup files of {{shell}}, your login shell. Add this line to the file below yourself:",
                { shell: reason.shell },
              ),
      };
    case "symlink":
      return {
        ...notice,
        message: t(
          "This startup file is a symlink, which Fadogen leaves to your dotfile manager. Add this line to the file it points to:",
        ),
      };
    case "unreadable":
      return {
        ...notice,
        detail: reason.detail,
        message: t("Fadogen could not read this startup file. Add this line to it yourself:"),
      };
    case "unwritable":
      return {
        ...notice,
        detail: reason.detail,
        message: t("Fadogen could not write this startup file. Add this line to it yourself:"),
      };
    case "nuUnanswered":
      return {
        ...notice,
        message: t(
          "nu did not name its autoload directory, so Fadogen wrote no file for nushell. Add this line to your config.nu yourself:",
        ),
      };
  }
}
