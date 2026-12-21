import { placeholdersOf } from "./literals";
import { type TsCase } from "./mapper";
import { readFileSync, readdirSync } from "node:fs";
import { LOCALES_DIR } from "./sources";

/** Translations whose placeholders no longer match the key they translate.
 *
 *  The checks above stop at the English key, which is also the source text.
 *  i18next substitutes on the TRANSLATED value, so a locale spelling
 *  `{{details}}` where the key says `{{detail}}` resolves nothing and the user
 *  reads the placeholder, the same symptom as an unmapped kind. `i18n:check`
 *  does not see it either: the key is unchanged, so extraction is satisfied.
 *
 *  This is the one check here that reads data rather than shape, which is why
 *  it reaches outside the two files: what a locale carries for these keys is
 *  as much part of what the user gets as the arm that selects them. */
export function localizedMessages(cases: TsCase[]): string[] {
  const failures: string[] = [];
  // Directories only: a README for translators, or a .DS_Store, would
  // otherwise be read as a locale and abort the whole file on ENOTDIR.
  for (const entry of readdirSync(LOCALES_DIR, { withFileTypes: true })) {
    if (!entry.isDirectory()) continue;
    const locale = entry.name;
    const path = `${LOCALES_DIR}/${locale}/translation.json`;
    const resources = JSON.parse(readFileSync(path, "utf8")) as Record<string, string>;
    for (const entry of cases) {
      const key = entry.key;
      // A template interpolating `count` makes i18next pick a plural form:
      // it looks up `key_one`, `key_other` and the rest its CLDR rules give
      // the locale, and the bare key is never displayed. Reading only the bare
      // key would report a correct plural set as missing, and let a leftover
      // base value stand in for forms that are themselves wrong.
      const names = placeholdersOf(key, true).names;
      const plural = names.includes("count");
      // `context` is i18next's other reserved option: given one, it looks up
      // `key_<value>` first and falls back to the bare key. Its values come
      // from the backend at runtime, so which forms exist cannot be known
      // here; any that does is validated, and one whose placeholders drifted
      // would otherwise be served with nothing to say so.
      // Every suffixed form, not one segment's worth: the context value comes
      // from the backend at runtime, so which one is selected cannot be known
      // here, and a context combines with a plural category into
      // `key_admin_one`. Any form that exists can be served, so any form that
      // exists is validated.
      const contextual = names.includes("context")
        ? Object.keys(resources).filter((candidate) =>
            new RegExp(`^${key.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}_.+$`).test(candidate),
          )
        : [];
      // The categories this locale actually selects, from CLDR: English picks
      // between `one` and `other`, French also has `many`. Enumerating the
      // suffixed keys that happen to be there instead would accept a stray
      // `_bogus` as a plural set, and an English `_one` with no `_other` would
      // leave every count above one with no message at all.
      // i18next takes `_zero` for a count of exactly zero, ahead of the CLDR
      // category that would otherwise apply, so it is validated wherever a
      // locale defines it. Optional, unlike the categories, which are all
      // required.
      const forms = plural
        ? [
            ...new Intl.PluralRules(locale)
              .resolvedOptions()
              .pluralCategories.map((category) => `${key}_${category}`),
            ...(typeof resources[`${key}_zero`] === "string" ? [`${key}_zero`] : []),
          ]
        : [key, ...contextual];
      // With both, the plural categories are required and every contextual
      // form validated on top of them.
      const required = plural ? [...new Set([...forms, ...contextual])] : forms;
      for (const form of required) {
        const translated = resources[form];
        if (typeof translated !== "string") {
          failures.push(`${locale}: no translation for ${form}`);
          continue;
        }
        // An empty translation is worse than a missing one: `i18n.t` returns
        // the empty string, which is not null, so `?? error.message` does not
        // catch it and the user gets a notification with nothing in it.
        // i18next expands `$t(other.key)` at display time, bringing in whatever
        // placeholders that other message holds without any argument to fill
        // them. Refused rather than resolved: an error message is short, and
        // following the indirection would mean reimplementing the resolver.
        if (translated.includes("$t(")) {
          failures.push(`${locale}: ${form} delegates to another message with $t()`);
          continue;
        }
        if (translated.trim() === "") {
          failures.push(`${locale}: ${form} translated to an empty string`);
          continue;
        }
        // English is the source text: the key IS the message, and `i18n.t`
        // shows the resource, not the key. Letting the wording drift there
        // would show the user something the "exact template" check says is
        // displayed. A plural or context form is a different sentence from its
        // key by design, so only the bare key is held to it.
        if (locale === "en" && form === key && translated !== key) {
          failures.push(`en: ${key} reads ${translated}`);
          continue;
        }
        const expected = placeholdersOf(entry.key, true);
        // `decoded`: JSON.parse already turned the escapes into text, so a
        // backslash here is a literal one (a Windows path, say) and refusing it
        // would block a perfectly good translation.
        const got = placeholdersOf(translated, true);
        if (got.malformed.length > 0) {
          failures.push(`${locale}: ${form} translated with ${got.malformed.join(", ")}`);
        } else if (
          // A plural form may legitimately leave `count` out: English `_one`
          // reads "one file", not "{{count}} files". Every other placeholder
          // the template names still has to be there, or its value is lost on
          // that form alone.
          expected.names
            .filter((name) => !plural || name !== "count")
            .some((name) => !got.names.includes(name)) ||
          got.names.some((name) => !expected.names.includes(name))
        ) {
          failures.push(
            `${locale}: ${form} translated with [${got.names.join(", ")}], expected [${expected.names.join(", ")}]`,
          );
        }
      }
    }
  }
  return failures;
}
