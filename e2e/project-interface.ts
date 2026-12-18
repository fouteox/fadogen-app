import { writeFileSync } from "node:fs";
import path from "node:path";

import { $, browser, expect } from "@wdio/globals";

import { LOGS } from "./paths.ts";

type Screenshot = (name: string) => Promise<void>;

async function readReport<T>(script: string): Promise<T> {
  const report: unknown = await browser.execute(script);
  if (typeof report !== "string") throw new Error("Missing WebView report");
  return JSON.parse(report);
}

// Measure the real label boxes, since each native radio is visually hidden.
// A title can truncate, but its full text must then be reachable by keyboard.
const measure = `
  const heading = document.querySelector("main h1");
  const toolbar = heading.closest("[data-tauri-drag-region]");
  const group = toolbar.querySelector('[role="radiogroup"][aria-label="Project view"]');
  const radios = group ? [...group.querySelectorAll('input[type="radio"][name="project-space"]')] : [];
  const issues = [];
  const address = document.querySelector('main section[aria-label="Local URL"] h2 button');
  const addressWidth = address?.clientWidth ?? 0;
  if (!address || addressWidth < Math.min(address.scrollWidth, 120)) {
    issues.push('Local URL is missing or too narrow');
  }
  if (heading.textContent !== 'manual-app' ||
      (heading.scrollWidth > heading.clientWidth && heading.tabIndex !== 0)) {
    issues.push('Inaccessible project name');
  }
  if (radios.length !== 2 || !radios[0].checked || radios[1].checked) {
    issues.push('Expected Development to be selected');
  }
  const start = [...toolbar.querySelectorAll('button')].find(button => button.textContent.trim() === 'Start');
  const targets = [
    ['Back', toolbar.querySelector('button[aria-label="Back"]')],
    ['Development', radios[0]?.labels[0]],
    ['Production', radios[1]?.labels[0]],
    ['Start', start],
  ];
  const boxes = [];
  for (const [name, node] of targets) {
    if (!node || !(node.getAttribute('aria-label') || node.textContent).includes(name)) {
      issues.push('Missing label: ' + name);
      continue;
    }
    const {left, top, right, bottom, width, height} = node.getBoundingClientRect();
    if (width < 24 || height < 24 || left < -1 || top < -1 ||
        right > innerWidth + 1 || bottom > innerHeight + 1 ||
        !node.contains(document.elementFromPoint(left + width/2, top + height/2))) {
      issues.push('Small, clipped or covered: ' + name);
    }
    for (const box of boxes) {
      if (Math.min(right, box.right) - Math.max(left, box.left) > 1 &&
          Math.min(bottom, box.bottom) - Math.max(top, box.top) > 1) {
        issues.push(name + ' overlaps ' + box.name);
      }
    }
    boxes.push({name, left, top, right, bottom});
  }
  // Only test solid, opaque colors on the same element. Let the engine
  // convert its computed colors, including OKLCH, to sRGB for WCAG contrast.
  const canvas = document.createElement('canvas').getContext('2d');
  function luminance(color) {
    canvas.clearRect(0, 0, 1, 1);
    canvas.fillStyle = 'transparent';
    canvas.fillStyle = color;
    canvas.fillRect(0, 0, 1, 1);
    const [r, g, b, a] = canvas.getImageData(0, 0, 1, 1).data;
    if (a !== 255) return null;
    const linear = c => c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
    return 0.2126 * linear(r / 255) + 0.7152 * linear(g / 255) + 0.0722 * linear(b / 255);
  }
  const style = start && getComputedStyle(start);
  let contrast = null;
  if (canvas && style?.backgroundImage === 'none' && style.opacity === '1') {
    const fg = luminance(style.color);
    const bg = luminance(style.backgroundColor);
    if (fg !== null && bg !== null) {
      contrast = (Math.max(fg, bg) + 0.05) / (Math.min(fg, bg) + 0.05);
      if (contrast < 4.5) issues.push('Low Start contrast: ' + contrast);
    }
  }
  return JSON.stringify({viewport: [innerWidth, innerHeight], boxes, addressWidth, contrast, issues});
`;

// Scale the root and the fixed-size text in the toolbar and journal. Measure
// from the WebView's defaults, leaving both the OS and existing styles intact.
export async function checkProjectLayout(screenshot: Screenshot) {
  await $(
    'main [role="tablist"][aria-label="Processes"] [role="tab"][title="web"][aria-selected="true"]',
  ).waitForDisplayed();
  await $('main button[aria-label="Copy address"]').waitForDisplayed();
  const fonts = `
    const selectors = [
      'html',
      'main [role="radiogroup"] label',
      'main [data-tauri-drag-region] button[data-slot="button"]',
      'main [role="tab"]'
    ];
    return JSON.stringify(selectors.map(selector =>
      [selector, parseFloat(getComputedStyle(document.querySelector(selector)).fontSize)]
    ));
  `;
  const readFonts = () => readReport<[string, number][]>(fonts);
  const baseline = await readFonts();
  const failures: string[] = [];
  try {
    for (const percent of [100, 125, 150, 200]) {
      const expected = baseline.map(
        ([selector, size]) => [selector, (size * percent) / 100] as const,
      );
      if (percent > 100) {
        const css = expected
          .map(([selector, size]) => `${selector}{font-size:${size}px!important}`)
          .join("");
        await browser.execute(`
          const style = document.getElementById('e2e-project-text') || document.createElement('style');
          style.id = 'e2e-project-text';
          style.textContent = ${JSON.stringify(css)};
          document.head.append(style);
        `);
      }
      const name = "project-text-" + percent;
      await browser.waitUntil(
        async () => {
          const rendered = await readFonts();
          return expected.every(([, size], i) => Math.abs(rendered[i][1] - size) <= 0.1);
        },
        { timeout: 5000, interval: 100, timeoutMsg: "Text transition did not finish in " + name },
      );
      await screenshot(name);
      const actual = await readFonts();
      const result = await readReport<{ issues: string[] }>(measure);
      for (const [index, [selector, size]] of expected.entries()) {
        if (Math.abs(actual[index][1] - size) > 0.1)
          result.issues.push("Text did not scale: " + selector);
      }
      writeFileSync(
        path.join(LOGS, name + ".json"),
        JSON.stringify({ ...result, fonts: actual }, null, 2),
      );
      failures.push(...result.issues.map((issue) => name + ": " + issue));
    }
  } finally {
    await browser.execute("document.getElementById('e2e-project-text')?.remove()");
  }
  await browser.waitUntil(
    async () => {
      const restored = await readFonts();
      return restored.every(([, size], i) => Math.abs(size - baseline[i][1]) <= 0.1);
    },
    { timeout: 5000, interval: 100, timeoutMsg: "Project text did not return to its initial size" },
  );
  expect(failures).toEqual([]);
}

// The embedded driver has no physical keyboard. Send Escape to the focused
// editor and let the dialog handle dismissal and restore focus itself.
export async function checkProcessKeyboard(screenshot: Screenshot) {
  await $('button[aria-label="Edit web"]').click();
  await browser.waitUntil(
    () =>
      browser.execute<boolean, []>(
        `return document.activeElement.matches('[role="dialog"] input[name="name"]');`,
      ),
    { timeout: 5000, timeoutMsg: "Editing web did not focus the process name" },
  );
  await screenshot("project-edit-focus");
  await browser.execute(`
    document.activeElement.dispatchEvent(new KeyboardEvent('keydown', {
      key: 'Escape', code: 'Escape', bubbles: true, cancelable: true
    }));
  `);
  await $('[role="dialog"]').waitForExist({ reverse: true, timeout: 5000 });
  await browser.waitUntil(
    () =>
      browser.execute<boolean, []>(
        `return document.activeElement.matches('button[aria-label="Manage processes"]');`,
      ),
    { timeout: 5000, timeoutMsg: "Escape did not restore focus to Manage processes" },
  );
  await screenshot("project-return-focus");
}
