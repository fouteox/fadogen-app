import { displayPathWiring } from "./error-coverage/display";
import { i18nextWiring } from "./error-coverage/i18next";
import { placeholdersOf, unreadableLiterals } from "./error-coverage/literals";
import { tsCases } from "./error-coverage/mapper";
import {
  errorArgsContainerRules,
  errorArgsVariants,
  reservedFieldTypes,
} from "./error-coverage/rust-args";
import { rustKinds } from "./error-coverage/rust-kinds";
import { serializationWiring, unreachableImplementations } from "./error-coverage/rust-wire";
import { localizedMessages } from "./error-coverage/translations";

import { describe, expect, test } from "bun:test";

// `translateAppError` maps an AppError `kind` to a static i18n key. A kind
// with no arm falls through to `default: return null`, and `getErrorMessage`
// then shows `error.message`, which is the Rust message TEMPLATE. The user
// reads "{{name}} is not installed", placeholder included. That is not
// hypothetical: the `notInstalled` kind shipped without an arm and was only
// fixed in #97.
//
// Nothing else catches it. An unmapped kind adds no i18n key, so
// `i18next-cli extract --ci` stays green. `kind` is exported as a bare
// `string` by tauri-specta (see `wire::AppError` in error.rs), so `tsc`
// has nothing to check it against. No test exercised the pair.
// `.opencodereview/rule.json` states the invariant, but a review rule only
// ever sees a diff, which is why the existing gap went unnoticed for so long.
//
// So both sides are parsed here and compared. The parsers consume their input
// from end to end and report every shape they do not recognize: a silently
// partial extraction would let this guard pass on the very defect it exists to
// catch, since an arm the parser missed simply would not be in the set.

const rust = rustKinds();
const ts = tsCases();
const argsVariants = errorArgsVariants();

describe("AppError kind coverage", () => {
  test("both files still have the shape this guard reads", () => {
    // Everything below compares two sets. A parser that quietly returned half
    // of one would agree with the other and report nothing, so the parsers
    // are checked before their output is trusted: every arm and every clause
    // must have been classified, and the fallback that makes an unmapped kind
    // visible to the user must still be the one described above.
    expect({
      rustArmsNotClassified: rust.unrecognized,
      errorInfoNotRead: rust.unread,
      implementationsUnreachable: unreachableImplementations(rust.errorInfoOwners, rust.delegating),
      errorArgsContainerRules: errorArgsContainerRules(),
      serializationWiring: serializationWiring(),
      displayPathWiring: displayPathWiring(),
      switchClausesNotClassified: ts.unrecognized,
      fallsBackToNull: ts.fallsBackToNull,
      translationsAdrift: localizedMessages(ts.cases),
      literalsUnreadable: unreadableLiterals,
      reservedFieldTypes,
      i18nextWiring: i18nextWiring(),
    }).toEqual({
      rustArmsNotClassified: [],
      errorInfoNotRead: [],
      implementationsUnreachable: [],
      errorArgsContainerRules: [],
      serializationWiring: [],
      displayPathWiring: [],
      switchClausesNotClassified: [],
      fallsBackToNull: true,
      translationsAdrift: [],
      literalsUnreadable: [],
      reservedFieldTypes: [],
      i18nextWiring: [],
    });
    // A parse that silently found nothing would satisfy every check above.
    expect(rust.kinds.length).toBeGreaterThan(50);
    expect(ts.cases.length).toBeGreaterThan(50);
    // `impl Serialize for AppError` renamed or restructured is coverage lost
    // in silence: its arms are what actually reach the frontend.
    expect(rust.sources).toContain("AppError");
  });

  test("every kind the backend emits has an arm in translateAppError", () => {
    // The invariant AGENTS.md states, and the defect #97 fixed.
    const mapped = new Set(ts.cases.map((entry) => entry.kind));
    const unmapped = [
      ...new Set(
        rust.kinds
          .filter((entry) => !mapped.has(entry.kind))
          .map((entry) => `${entry.kind} (${entry.origin})`),
      ),
    ].sort();
    expect(unmapped).toEqual([]);
  });

  test("every arm of translateAppError matches a kind the backend emits", () => {
    // The other direction. A kind renamed on the Rust side leaves the old arm
    // behind, where it looks like coverage while the new kind has none; the
    // check above would still pass if the rename reused an existing arm. The
    // orphan also keeps an i18n key alive that nothing can ever display.
    const emitted = new Set(rust.kinds.map((entry) => entry.kind));
    const orphans = ts.cases.filter((entry) => !emitted.has(entry.kind)).map((entry) => entry.kind);
    expect(orphans).toEqual([]);
  });

  test("no kind is mapped twice", () => {
    // The second `case` for a kind is unreachable, and reading the switch is
    // then the only way to know which of the two messages the user gets.
    // `Set.add` returns the set, never a boolean: filtering on it would keep
    // nothing and the check would pass on any switch at all.
    const seen = new Set<string>();
    const duplicates = ts.cases
      .map((entry) => entry.kind)
      .filter((kind) => (seen.has(kind) ? true : (seen.add(kind), false)));
    expect(duplicates).toEqual([]);
  });

  test("a kind carries the same message template everywhere in error.rs", () => {
    // Several kinds are emitted from more than one domain error
    // (`invalidInput` from five of them). One arm translates all of them, so
    // two arms disagreeing on the template means the fallback text depends on
    // which domain raised the error while the translation does not.
    const templates = new Map<string, Set<string>>();
    for (const entry of rust.kinds) {
      const known = templates.get(entry.kind) ?? new Set<string>();
      known.add(entry.template);
      templates.set(entry.kind, known);
    }
    const divergent = [...templates]
      .filter(([, known]) => known.size > 1)
      .map(([kind, known]) => `${kind}: ${[...known].join(" | ")}`);
    expect(divergent).toEqual([]);
  });

  test("each arm translates the exact template the backend sends", () => {
    // `getErrorMessage` falls back to `error.message`, the Rust template, so
    // the two are the same string shown by two paths. They must also match
    // because the i18n key IS the English text: a key that drifts from the
    // template silently gives the user two different sentences for one error.
    const templates = new Map(rust.kinds.map((entry) => [entry.kind, entry.template]));
    const drifted = ts.cases
      .filter((entry) => templates.has(entry.kind) && templates.get(entry.kind) !== entry.key)
      .map((entry) => `${entry.kind}\n  rust: ${templates.get(entry.kind)}\n  ts:   ${entry.key}`);
    expect(drifted).toEqual([]);
  });

  test("each arm interpolates exactly the placeholders its template names", () => {
    // A mapped kind is not enough. A template placeholder with no matching
    // value reaches the user as the literal `{{name}}`, which is the same
    // symptom #97 fixed, and a value passed for a placeholder that no longer
    // exists is dead weight that hides the missing one.
    const mismatched = ts.cases
      .map((entry) => {
        const expected = placeholdersOf(entry.key, true).names;
        const passed = entry.interpolations.map((value) => value.name).sort();
        // `args` is keyed by the serialized ErrorArgs field, so the property
        // name and the field it reads are the same name.
        const misread = entry.interpolations
          .filter((value) => value.name !== value.source)
          .map((value) => `${value.name} reads args.${value.source}`);
        // `count` decides which plural form i18next serves, and it decides on
        // a number: coerced to a string it selects none of the forms
        // `localizedMessages` validates, and the user reads the bare key for
        // every count. Every other value is displayed, so it is a string.
        const miscoerced = entry.interpolations
          .filter((value) => value.coercion !== (value.name === "count" ? "Number" : "interp"))
          .map((value) => `${value.name} passed through ${value.coercion}`);
        if (
          JSON.stringify(expected) === JSON.stringify(passed) &&
          misread.length === 0 &&
          miscoerced.length === 0
        )
          return null;
        return `${entry.kind}: template ${JSON.stringify(expected)}, passed ${JSON.stringify(passed)}${
          misread.length ? `, ${misread.join(", ")}` : ""
        }${miscoerced.length ? `, ${miscoerced.join(", ")}` : ""}`;
      })
      .filter((failure) => failure !== null);
    expect(mismatched).toEqual([]);
  });

  test("each arm's ErrorArgs variant carries the fields its template names", () => {
    // Closes the chain on the backend side. The checks above compare the
    // template with what the frontend reads; this one compares it with what
    // the backend actually serializes. Pairing `{{name}}` with
    // `ErrorArgs::Detail` sends no `name` at all, and the frontend renders an
    // empty string where the value belonged, a sentence missing its subject
    // with nothing to show which error it came from.
    const mismatched = rust.kinds
      .map((entry) => {
        const declarations = argsVariants.get(entry.argsVariant);
        if (!declarations)
          return `${entry.origin}: ErrorArgs::${entry.argsVariant} is not a known variant`;
        const expected = placeholdersOf(entry.template, true).names;
        // Every declaration, not any one of them: a platform whose declaration
        // disagrees serializes nothing for the field its template names, and
        // the user reads an empty string on that platform alone.
        const disagreeing = declarations
          .map((fields) => [...fields].sort())
          .filter((provided) => JSON.stringify(expected) !== JSON.stringify(provided));
        if (disagreeing.length === 0) return null;
        return `${entry.origin}: template ${JSON.stringify(expected)}, ErrorArgs::${entry.argsVariant} provides ${disagreeing.map((provided) => JSON.stringify(provided)).join(" and ")}`;
      })
      .filter((failure) => failure !== null);
    expect(mismatched).toEqual([]);
  });
});
