import { afterEach, describe, expect, test } from "bun:test";
import i18n from "@/i18n";
import type { AppError } from "@/bindings";
import { getErrorMessage } from "./utils";

// What the backend serializes when the dynamic loader refuses PHP-FPM, as
// measured on Fedora 42.
const missingSharedLibrary: AppError = {
  kind: "missingSharedLibrary",
  message: "{{service}} cannot start: the shared library {{library}} is missing from this system",
  args: { service: "PHP-FPM 8.4", library: "libcrypt.so.1" },
};

describe("getErrorMessage on a missing shared library", () => {
  afterEach(async () => {
    await i18n.changeLanguage("en");
  });

  test("names the service and the library", () => {
    expect(getErrorMessage(missingSharedLibrary, "fallback")).toBe(
      "PHP-FPM 8.4 cannot start: the shared library libcrypt.so.1 is missing from this system",
    );
  });

  test("names them in French too", async () => {
    await i18n.changeLanguage("fr");

    const message = getErrorMessage(missingSharedLibrary, "fallback");

    expect(message).toContain("PHP-FPM 8.4");
    expect(message).toContain("libcrypt.so.1");
    expect(message).not.toContain("cannot start");
    expect(message).not.toContain("{{");
  });
});
