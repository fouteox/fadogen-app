import { STRING_LITERAL, literalValue, placeholdersOf } from "./literals";
import { closeOf, isTrailingNoise, moduleIndexOf, scanTopLevel, splitTopLevel } from "./scan";
import { TS_FILE, tsSource } from "./sources";

export interface TsCase {
  kind: string;
  /** i18n key, as the literal is written in the source. */
  key: string;
  /** `{ name: interp(args.source) }` pairs passed to `i18n.t`. */
  interpolations: { name: string; coercion: string; source: string }[];
}

/** The `case` arms of `translateAppError`'s switch.
 *
 *  Like the Rust side, clauses are cut by scanning the switch body end to end,
 *  so a clause this file cannot read is reported rather than skipped. */
export function tsCases(): { cases: TsCase[]; unrecognized: string[]; fallsBackToNull: boolean } {
  const fnAt = moduleIndexOf(tsSource, "function translateAppError(");
  if (fnAt === -1) throw new Error(`no \`translateAppError\` in ${TS_FILE}`);
  const switchAt = tsSource.indexOf("switch (kind) {", fnAt);
  if (switchAt === -1) throw new Error("`translateAppError` no longer switches on `kind`");
  const open = tsSource.indexOf("{", switchAt);
  const end = closeOf(tsSource, open);

  const cases: TsCase[] = [];
  const unrecognized: string[] = [];
  let fallsBackToNull = false;

  // The switch must be the whole function. A guard before it (`if (kind ===
  // "shell") return null;`) leaves every clause in place and readable, so the
  // kind it intercepts still counts as mapped while the user gets the raw
  // template; anything after the switch could do the same.
  const fnOpen = scanTopLevel(tsSource, fnAt, tsSource.length, (at) => tsSource[at] === "{");
  const fnEnd = closeOf(tsSource, fnOpen);
  const beforeSwitch = tsSource.slice(fnOpen + 1, switchAt);
  const afterSwitch = tsSource.slice(end + 1, fnEnd);
  if (!isTrailingNoise(beforeSwitch) || !isTrailingNoise(afterSwitch)) {
    unrecognized.push("translateAppError runs code outside its switch");
  }

  // Clause labels, at the top level of the switch body only: a `case` nested
  // in some inner switch is not one of these.
  const isLabel = (at: number) =>
    /[\s{]/.test(tsSource[at - 1] ?? " ") &&
    (tsSource.startsWith("case ", at) || tsSource.startsWith("default:", at));
  const labels: number[] = [];
  for (let i = open + 1; i < end;) {
    const found = scanTopLevel(tsSource, i, end, isLabel);
    if (found === end) break;
    labels.push(found);
    i = found + 1;
  }

  const leading = tsSource.slice(open + 1, labels[0] ?? end);
  if (!isTrailingNoise(leading)) {
    unrecognized.push(`statement before the first clause: ${leading.trim().slice(0, 60)}`);
  }

  // Labels may stack: `case "a": case "b": return …;` maps both kinds to one
  // message. A label whose body is empty carries the next one's return, so the
  // pending ones are held until a body turns up.
  let stacked: string[] = [];
  for (const [index, start] of labels.entries()) {
    const clauseEnd = labels[index + 1] ?? end;
    const clause = tsSource.slice(start, clauseEnd);
    // Each clause is one `return …;`. Cutting at that semicolon rather than at
    // the next label keeps the section comment that follows out of the
    // statement, and leaves anything else after it visible as unread code.
    const label = /^(?:case ("(?:[^"\\]|\\.)*")|default):/.exec(clause);
    if (!label) {
      unrecognized.push(`unreadable clause: ${clause.trim().slice(0, 60)}`);
      continue;
    }
    const bodyStart = start + label[0].length;
    if (label[1] !== undefined && isTrailingNoise(tsSource.slice(bodyStart, clauseEnd))) {
      stacked.push(JSON.parse(label[1]) as string);
      continue;
    }
    const semicolon = scanTopLevel(tsSource, bodyStart, clauseEnd, (at) => tsSource[at] === ";");
    const statement = tsSource.slice(bodyStart, semicolon).trim();
    const trailing = tsSource.slice(Math.min(semicolon + 1, clauseEnd), clauseEnd);
    if (semicolon === clauseEnd || !isTrailingNoise(trailing)) {
      unrecognized.push(`${label[0]} is followed by code this file cannot read`);
      continue;
    }
    if (label[1] === undefined) {
      if (stacked.length > 0) {
        unrecognized.push(`case labels ${stacked.join(", ")} fall through to the default`);
        stacked = [];
      }
      // The fallback is what turns an unmapped kind into the raw template the
      // user sees, so this guard's whole premise rests on it.
      fallsBackToNull = statement === "return null";
      continue;
    }
    const kind = JSON.parse(label[1]) as string;
    const call = /^return i18n\.t\(/.exec(statement);
    if (!call || !statement.endsWith(")")) {
      unrecognized.push(
        `${kind}: expected \`return i18n.t(…);\`, got \`${statement.slice(0, 60)}\``,
      );
      continue;
    }
    // The call must BE the expression, not merely start it. `i18n.t("a") &&
    // i18n.t("b")` opens and closes correctly, and reading only the first call
    // would record the key the arm does not return: the first translation is
    // non-empty, so the user reads the second.
    const openParen = statement.indexOf("(");
    if (closeOf(statement, openParen) !== statement.length - 1) {
      unrecognized.push(
        `${kind}: something follows the i18n.t call: \`${statement.slice(0, 60)}\``,
      );
      continue;
    }
    const args = splitTopLevel(statement, openParen);
    if (args.length < 1 || args.length > 2 || !STRING_LITERAL.test(args[0])) {
      unrecognized.push(
        `${kind}: expected \`i18n.t("key"[, values])\`, got ${args.length} argument(s)`,
      );
      continue;
    }
    const interpolations: { name: string; coercion: string; source: string }[] = [];
    if (args.length === 2) {
      // Closing brace last, for the same reason: `{ … }.redact()` reads as the
      // expected object while what reaches i18next is whatever the call
      // returns, an empty one included, and the placeholder shows through.
      if (!args[1].startsWith("{") || closeOf(args[1], 0) !== args[1].length - 1) {
        unrecognized.push(`${kind}: expected an object of values, got \`${args[1].slice(0, 60)}\``);
        continue;
      }
      let readable = true;
      for (const property of splitTopLevel(args[1], 0)) {
        // `interp` is what coerces a value i18next would otherwise drop, so
        // the shape is fixed rather than "some expression".
        // Two coercions, and which one is used matters: `interp` returns a
        // string, and i18next selects a plural form on a NUMBER, so `count`
        // passed through `interp` selects nothing and the user reads the bare
        // key. `Number` is the shape for it.
        const parsed =
          /^([\p{ID_Continue}]+):\s*(interp|Number)\(args\.([\p{ID_Continue}]+)\)$/u.exec(
            property.replace(/\s+/g, " "),
          );
        if (!parsed) {
          unrecognized.push(
            `${kind}: expected \`name: interp(args.name)\`, got \`${property.slice(0, 60)}\``,
          );
          readable = false;
          break;
        }
        interpolations.push({ name: parsed[1], coercion: parsed[2], source: parsed[3] });
      }
      if (!readable) continue;
    }
    const { malformed } = placeholdersOf(literalValue(args[0]), true);
    if (malformed.length > 0) {
      unrecognized.push(`${kind}: key holds unreadable placeholders ${malformed.join(", ")}`);
      continue;
    }
    for (const pending of [...stacked, kind]) {
      cases.push({ kind: pending, key: literalValue(args[0]), interpolations });
    }
    stacked = [];
  }
  return { cases, unrecognized, fallsBackToNull };
}
