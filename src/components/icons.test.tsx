import { describe, expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import * as icons from "./icons";

describe("brand icon accessibility", () => {
  for (const [name, Icon] of Object.entries(icons)) {
    test(`${name} is decorative beside its existing text label`, () => {
      const markup = renderToStaticMarkup(createElement(Icon));
      expect(markup).toContain('aria-hidden="true"');
      expect(markup).toContain('focusable="false"');
    });

    test(`${name} exposes an explicit accessible name`, () => {
      for (const label of [{ "aria-label": name }, { "aria-labelledby": "provider-name" }]) {
        const markup = renderToStaticMarkup(createElement(Icon, label));
        expect(markup).toContain('role="img"');
        expect(markup).not.toContain('aria-hidden="true"');
      }
    });
  }
});
