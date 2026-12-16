import { HTML_ENTRY, entryFile, reachesFromEntry } from "./entry";
import { readFileSync, readdirSync } from "node:fs";
import { closeOf, scanTopLevel, withoutComments } from "./scan";
import { LOCALES_DIR } from "./sources";

export const I18N_ENTRY = "src/i18n/index.ts";

/** The premises the translation checks rest on, read from the runtime wiring.
 *
 *  `localizedMessages` compares a backend template against a key of a locale
 *  file on disk, which says nothing unless i18next serves that very file for
 *  that language and looks the key up whole. It walks the locales directory,
 *  so every directory it would read has to be wired here too, under its own
 *  name: `fr` pointed at the English import leaves both files matching their
 *  templates while every notification comes out in the wrong language.
 *
 *  Templates carry `:` and `.`, so a restored separator would split them into
 *  a namespace or a path and every lookup would miss, while the files
 *  themselves still agree with the backend. */
export function i18nextWiring(): string[] {
  const raw = readFileSync(I18N_ENTRY, "utf8");
  // Two views of the same text, character for character: structure is found on
  // the one with the literals blanked, and every slice is taken from the one
  // that still holds them. A module-level string spelling `i18n.init({ … })`
  // would otherwise be read as the configuration, and a lone `"{"` in a string
  // would shift the brace depth of everything after it.
  const blanked = withoutComments(raw, true, false);
  const source = withoutComments(raw, false, false);
  const anomalies: string[] = [];
  // Imported for its side effect somewhere the application actually runs. Left
  // out of the graph, or reduced to type-only imports, everything below is
  // parsed and validated while `init` never runs: the mapper then calls an
  // instance with no resources and returns the English keys.
  // Reached from the entry point the application actually starts at, not
  // merely imported somewhere: a dead component importing it runs nothing, and
  // everything below would be validated on an instance whose `init` never
  // fires, the mapper then returning the English keys. The graph is walked
  // from `main.tsx` through the imports that survive compilation.
  if (!reachesFromEntry(I18N_ENTRY)) {
    anomalies.push(`${entryFile() ?? HTML_ENTRY} no longer reaches ${I18N_ENTRY} at runtime`);
  }
  // Located by module-scope syntax on the blanked view, then read on the intact
  // one: blanking erases the very path an import is identified by, so the
  // structure and the value come from the two views in turn. Anchoring it
  // makes explicit what the lexer happens to give here anyway, single-quoted
  // and template strings being blanked whatever `blankStrings` says.
  const instance = [...blanked.matchAll(/^import\s+(\w+)\s+from\s/gm)]
    .map((found) => ({
      binding: found[1],
      path: /^\s*("[^"]*")\s*;/.exec(source.slice(found.index + found[0].length))?.[1],
    }))
    .find((entry) => entry.path === '"i18next"');
  if (!instance) return [`${I18N_ENTRY} no longer imports i18next`];
  // The call on the i18next instance itself, at module scope: an unrelated
  // `telemetry.init({ … })` of the right shape, or a helper whose parameter
  // carries the same name, would answer for it while the real configuration is
  // broken or gone. Only `use` may sit between, it being the one method that
  // returns the same instance: `cloneInstance().init(…)` configures a copy and
  // leaves the singleton the arms call uninitialised.
  const call = [
    ...blanked.matchAll(
      new RegExp(
        `\\b${instance.binding}\\s*(?:\\.use\\s*\\([^()]*\\)\\s*)*\\.init\\s*\\(\\s*\\{`,
        "g",
      ),
    ),
  ].find((found) => {
    let depth = 0;
    for (let at = 0; at < found.index; at++) {
      if (blanked[at] === "{") depth++;
      else if (blanked[at] === "}") depth--;
    }
    if (depth !== 0) return false;
    // A statement of its own, not a branch: `if (import.meta.env.DEV)
    // i18n.init(…)` and `enabled && i18n.init(…)` both sit at depth zero and
    // leave the singleton unconfigured wherever the condition fails. What
    // precedes it has to end a statement.
    const before = blanked.slice(0, found.index).replace(/\s+$/, "");
    return before === "" || /[;}]$/.test(before);
  });
  if (!call) {
    return [`${I18N_ENTRY} no longer calls \`${instance.binding}.init\` at module scope`];
  }
  const open = call.index + call[0].length - 1;
  const configuration = source.slice(call.index, closeOf(blanked, open) + 1);
  const configurationBlanked = blanked.slice(call.index, closeOf(blanked, open) + 1);
  // A spread can replace anything declared before it, and nothing here can
  // evaluate what it holds: `nsSeparator: false, ...runtimeOptions` reads as
  // wired while the option is overridden.
  if (configurationBlanked.includes("...")) {
    anomalies.push(`${I18N_ENTRY} spreads an unread object into its init call`);
  }
  // Top-level properties, throughout: i18next reads an option where it is
  // passed, and one of the same name nested in a freely keyed object would
  // answer for it once the real one is emptied or gone.
  const options = topLevelProperties(configuration, configurationBlanked);
  // A computed key can name any option, and nothing here can evaluate it:
  // `["res" + "ources"]: {}` placed after the literal one wins at runtime while
  // the validated map is the earlier, dead property. Refused like a spread,
  // and for the same reason.
  for (const option of options) {
    if (option.blanked.startsWith("[")) {
      anomalies.push(`${I18N_ENTRY} declares an unread computed option in its init call`);
      break;
    }
  }
  const resources = options.find((entry) => /^resources\s*:\s*\{/.test(entry.blanked));
  if (!resources) return [`${I18N_ENTRY} no longer declares \`resources\` in its init call`];
  const locales = topLevelProperties(
    resources.text.slice(resources.text.indexOf("{")),
    resources.blanked.slice(resources.blanked.indexOf("{")),
  );
  for (const entry of readdirSync(LOCALES_DIR, { withFileTypes: true })) {
    if (!entry.isDirectory()) continue;
    const locale = entry.name;
    // Found by module-scope syntax on the blanked view, then read on the
    // intact one: an import-shaped string elsewhere in the file would
    // otherwise name a binding that points somewhere else entirely. Blanking
    // erases the path, so the structure and the value come from the two views
    // in turn, at the same offsets.
    const imported = [...blanked.matchAll(/^import\s+(\w+)\s+from\s/gm)]
      .map((found) => ({
        binding: found[1],
        path: /^\s*("[^"]*")\s*;/.exec(source.slice(found.index + found[0].length))?.[1],
      }))
      .find((entry) => entry.path === `"./locales/${locale}/translation.json"`);
    if (!imported) {
      anomalies.push(`${I18N_ENTRY} no longer imports the ${locale} locale`);
      continue;
    }
    // The locale's own top-level entry, not a match anywhere under
    // `resources`: an `fr: { translation: fr }` decoy nested under the English
    // entry would answer for a top-level `fr` that serves English.
    const served = new RegExp(
      `^${locale}\\s*:\\s*\\{\\s*translation\\s*:\\s*${imported.binding}\\s*[,}]?\\s*\\}$`,
    );
    if (!locales.some((property) => served.test(property.blanked.replace(/\s+/g, " ").trim()))) {
      anomalies.push(
        `the ${locale} locale is no longer the \`translation\` resource for \`${locale}\``,
      );
    }
  }
  for (const option of ["keySeparator", "nsSeparator"]) {
    if (!options.some((entry) => new RegExp(`^${option}\\s*:\\s*false$`).test(entry.blanked))) {
      anomalies.push(`${option} is no longer \`false\` at the top level of the init call`);
    }
  }
  // Everything this file compares is spelled the way i18next spells it by
  // default: `{{name}}` for a placeholder, `key_one` for a plural form. An
  // option that respells either leaves templates, mapper and locales agreeing
  // on text the runtime no longer recognises, and the user reads the braces or
  // a missing-key fallback. Nothing here can follow a respelling, so it is
  // refused rather than tracked.
  // Every arm calls `i18n.t("sentence")` with no namespace, so the resources
  // wired above are only reached while `translation` is the default one.
  // Changed, every lookup misses and the user reads the English key.
  for (const option of ["defaultNS", "ns", "fallbackNS"]) {
    if (options.some((entry) => new RegExp(`^${option}\\s*:`).test(entry.blanked))) {
      anomalies.push(`${option} moves the arms away from the \`translation\` namespace`);
    }
  }
  for (const option of ["pluralSeparator", "contextSeparator"]) {
    if (options.some((entry) => new RegExp(`^${option}\\s*:`).test(entry.blanked))) {
      anomalies.push(`${option} respells the resource names this guard reads`);
    }
  }
  // i18next rejects a language absent from this list and falls back, so every
  // locale validated above would be present, correct, and never served.
  const supported = options.find((entry) => /^supportedLngs\s*:/.test(entry.blanked));
  if (supported) {
    // A literal array, read element by element: an expression such as
    // `["en", "fr"].filter(…)` holds both names in its text while its value
    // serves one, and looking for the names anywhere would call it complete.
    const listed = /^supportedLngs\s*:\s*\[([^\]]*)\]$/.exec(
      supported.text.replace(/\s+/g, " ").trim(),
    );
    const served = listed
      ? listed[1]
          .split(",")
          .map((element) => /^(["'`])([\s\S]*)\1$/.exec(element.trim())?.[2])
          .filter((element) => element !== undefined)
      : null;
    if (!served) {
      anomalies.push("supportedLngs is no longer a literal list this guard can read");
    } else {
      for (const entry of readdirSync(LOCALES_DIR, { withFileTypes: true })) {
        if (!entry.isDirectory()) continue;
        if (!served.includes(entry.name)) {
          anomalies.push(`supportedLngs leaves out the ${entry.name} locale this guard validates`);
        }
      }
    }
  }
  const interpolation = options.find((entry) => /^interpolation\s*:\s*\{/.test(entry.blanked));
  if (interpolation) {
    for (const delimiter of ["prefix", "suffix", "prefixEscaped", "suffixEscaped"]) {
      const overridden = topLevelProperties(
        interpolation.text.slice(interpolation.text.indexOf("{")),
        interpolation.blanked.slice(interpolation.blanked.indexOf("{")),
      ).some((entry) => new RegExp(`^${delimiter}\\s*:`).test(entry.blanked));
      if (overridden) {
        anomalies.push(`interpolation.${delimiter} overrides the \`{{…}}\` this guard reads`);
      }
    }
    // Escaping on, i18next turns an apostrophe or an ampersand in an error
    // argument into an entity, and every consumer of `getErrorMessage` renders
    // the result as text: the user reads `&#39;` where a quote belonged.
    const inner = topLevelProperties(
      interpolation.text.slice(interpolation.text.indexOf("{")),
      interpolation.blanked.slice(interpolation.blanked.indexOf("{")),
    );
    if (!inner.some((entry) => /^escapeValue\s*:\s*false$/.test(entry.blanked))) {
      anomalies.push("interpolation.escapeValue is no longer `false`");
    }
  } else {
    anomalies.push(`${I18N_ENTRY} no longer declares \`interpolation\` in its init call`);
  }
  return anomalies;
}

/** The top-level properties of an object literal, each returned both as
 *  written and with its literals blanked, so a caller can match structure on
 *  one and read values from the other. */
function topLevelProperties(text: string, blanked: string): { text: string; blanked: string }[] {
  const open = blanked.indexOf("{");
  if (open === -1) return [];
  const close = closeOf(blanked, open);
  const bounds: [number, number][] = [];
  let start = open + 1;
  for (let at = start; at < close;) {
    const comma = scanTopLevel(blanked, at, close, (position) => blanked[position] === ",");
    if (comma === close) break;
    bounds.push([start, comma]);
    start = comma + 1;
    at = comma + 1;
  }
  if (blanked.slice(start, close).trim() !== "") bounds.push([start, close]);
  return bounds.map(([from, to]) => ({
    text: text.slice(from, to).trim(),
    blanked: blanked.slice(from, to).trim(),
  }));
}
