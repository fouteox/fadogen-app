import { describe, expect, test } from "bun:test";
import { I18nextProvider } from "react-i18next";
import { renderToStaticMarkup } from "react-dom/server";
import { testI18n } from "@/test/render";
import { SupportEndedNotice } from "./support-ended-notice";

async function render(supportEndedOn: string | null, language = "en") {
  const i18n = await testI18n(language);
  return renderToStaticMarkup(
    <I18nextProvider i18n={i18n}>
      <SupportEndedNotice supportEndedOn={supportEndedOn} />
    </I18nextProvider>,
  );
}

describe("the page of a service whose upstream support ended", () => {
  test.each([
    ["en", "This version no longer receives updates."],
    ["fr", "Cette version ne reçoit plus de mises à jour."],
  ])("tells in %s that the version is no longer updated", async (language, sentence) => {
    const html = await render("2025-11-12", language);
    expect(html).toContain('role="note"');
    expect(html).toContain(sentence);
    expect(html).toContain("2025");
  });

  test("tells nothing while the major is supported", async () => {
    expect(await render(null)).toBe("");
  });
});
