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

describe("language brand colors", () => {
  for (const [name, Icon, fill] of [
    ["Rust", icons.RustIcon, "#000000"],
    ["Go", icons.GoIcon, "#00ADD8"],
  ] as const) {
    test(`${name} keeps its brand color beside muted text`, () => {
      const markup = renderToStaticMarkup(
        createElement(Icon, { className: "size-5 text-muted-foreground" }),
      );
      expect(markup).toContain(`fill="${fill}"`);
      expect(markup).toContain("size-5");
      expect(markup).not.toContain("currentColor");
    });
  }
});
