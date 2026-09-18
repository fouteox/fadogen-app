import { describe, expect, test } from "bun:test";
import { testI18n } from "@/test/render";
import { Mode, modeOptions } from "./project-creation";

const NOTE = {
  en: "The pod pins versions, it does not isolate the project's code from your machine.",
  fr: "Le pod épingle les versions, il n'isole pas le code du projet de votre machine.",
};

describe("what the creation form says of each mode", () => {
  test.each([
    ["en", "Runs in its own Podman pod", NOTE.en],
    ["fr", "Tourne dans son propre pod Podman", NOTE.fr],
  ])(
    "the Container card says in %s that its pod isolates nothing",
    async (language, runs, note) => {
      const { t } = await testI18n(language);
      const container = modeOptions(t).find((option) => option.value === Mode.container);
      expect(container?.description).toBe(`${runs}. ${note}`);
    },
  );

  test("the Native card, which has no pod, does not carry the note", async () => {
    const { t } = await testI18n();
    const native = modeOptions(t).find((option) => option.value === Mode.native);
    expect(native?.description).toBe("Runs on the PHP-FPM of its version");
  });
});
