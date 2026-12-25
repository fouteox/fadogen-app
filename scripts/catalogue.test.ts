import fs from "fs";
import { describe, expect, test } from "bun:test";
import { openCatalogue } from "./catalogue";

// Signed by `ssh-keygen`, and read by the tests of the app too.
const FIXTURES = "src-tauri/src/infra/catalogue/fixtures";
const SIGNERS = `${FIXTURES}/signers`;
const DOCUMENT = fs.readFileSync(`${FIXTURES}/composer.json`, "utf8");
const FILE = "metadata-composer.json";

describe("openCatalogue", () => {
  test("reads a catalogue from its sealed document", () => {
    expect(openCatalogue(FILE, JSON.parse(DOCUMENT), SIGNERS)).toEqual({ latest: "2.10.3" });
  });

  test("refuses a content changed after its signature", () => {
    const changed: unknown = JSON.parse(DOCUMENT.replace("2.10.3", "6.6.6"));
    expect(() => openCatalogue(FILE, changed, SIGNERS)).toThrow("signature refused");
  });

  test("refuses the signature of a key that is no signer", () => {
    const other = `${FIXTURES}/other-signers`;
    expect(() => openCatalogue(FILE, JSON.parse(DOCUMENT), other)).toThrow("signature refused");
  });

  test("refuses a catalogue that stands for another", () => {
    expect(() => openCatalogue("metadata-reverb.json", JSON.parse(DOCUMENT), SIGNERS)).toThrow(
      "it holds metadata-composer.json",
    );
  });

  test("refuses a document that seals nothing", () => {
    for (const document of [null, "{}", {}, { signed: 1, signature: 2 }, { latest: "2.10.3" }]) {
      expect(() => openCatalogue(FILE, document, SIGNERS)).toThrow("not a sealed catalogue");
    }
  });
});
