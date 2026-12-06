import { describe, expect, test } from "bun:test";
import { I18nextProvider } from "react-i18next";
import { renderToStaticMarkup } from "react-dom/server";
import type { Support } from "@/bindings";
import { testI18n } from "@/test/render";
import { SupportNotice } from "./support-notice";

async function render(support: Support, language = "en") {
  const i18n = await testI18n(language);
  return renderToStaticMarkup(
    <I18nextProvider i18n={i18n}>
      <SupportNotice support={support} />
    </I18nextProvider>,
  );
}

describe("the page of a service Homebrew retires", () => {
  test.each([
    ["en", "This version is deprecated: it stops receiving updates on"],
    ["fr", "Cette version est dépréciée : ses mises à jour"],
  ])("tells in %s when a deprecated version stops being updated", async (language, sentence) => {
    const html = await render({ state: "deprecated", updatesEndOn: "2026-11-30" }, language);
    expect(html).toContain('role="note"');
    expect(html).toContain(sentence);
    expect(html).toContain("2026");
  });

  test.each([
    ["en", "This version has received no updates since"],
    ["fr", "Cette version ne reçoit plus de mises à jour depuis le"],
  ])("tells in %s since when an ended version is no longer updated", async (language, sentence) => {
    const html = await render({ state: "ended", since: "2026-11-30" }, language);
    expect(html).toContain('role="note"');
    expect(html).toContain(sentence);
    expect(html).toContain("2026");
  });

  test("tells nothing while the major is supported", async () => {
    expect(await render({ state: "supported" })).toBe("");
  });
});
