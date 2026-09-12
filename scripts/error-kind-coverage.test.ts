import { existsSync, readdirSync, readFileSync } from "node:fs";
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
// `string` by tauri-specta (see `ts_proxy::AppError` in error.rs), so `tsc`
// has nothing to check it against. No test exercised the pair.
// `.opencodereview/rule.json` states the invariant, but a review rule only
// ever sees a diff, which is why the existing gap went unnoticed for so long.
//
// So both sides are parsed here and compared. The parsers consume their input
// from end to end and report every shape they do not recognize: a silently
// partial extraction would let this guard pass on the very defect it exists to
// catch, since an arm the parser missed simply would not be in the set.

const RUST_FILE = "src-tauri/src/error.rs";
const TS_FILE = "src/lib/utils.ts";
const GUARD_FILE = "src/types/index.ts";

/** The file with every comment blanked out, offsets and line breaks kept.
 *
 *  Every anchor below is a textual search, and a textual search is just as
 *  happy inside a comment: a retired `error_info` kept in one had its arms
 *  harvested as live kinds, an old mapper kept in one was the one read. Those
 *  were fixed one anchor at a time, and a new one appeared each round, in both
 *  directions at once, since a commented-out implementation also made a valid
 *  cleanup fail. Blanking the comments once removes the whole class instead:
 *  no search below can reach into one, and none has to remember to.
 *
 *  Double-quoted literals are left intact, being the data this file reads;
 *  `blankStrings` blanks those too, for the one caller that only asks whether a
 *  declaration exists. Template literals are always blanked: nothing here reads
 *  one, and a fixture holding an old implementation would otherwise be parsed
 *  as live code.
 *
 *  Rebuilt by slicing rather than through an array of characters: `[...source]`
 *  splits on code points while every offset here counts UTF-16 units, so one
 *  astral character before a comment shifted the blanking by one and left part
 *  of it behind. */
function withoutComments(source: string, blankStrings = false, nestedBlocks = false): string {
  let out = "";
  // The same text with the strings blanked as well, whatever `blankStrings`
  // says. It is what the slash heuristic looks back at: a parenthesis inside a
  // string, `if (String(")")) /"/…`, would otherwise be counted as syntax and
  // break the match that tells a control-flow parenthesis from a value.
  let probe = "";
  let last = 0;
  for (let i = 0; i < source.length;) {
    const end = skipOpaque(source, i, nestedBlocks, probe + source.slice(last, i));
    if (end === -1) {
      i++;
      continue;
    }
    const raw = source.slice(i, end);
    const blanked = raw.replace(/[^\n]/g, " ");
    // Raw literals are kept like ordinary ones: an arm may hold its kind or its
    // template in one, and blanking it would leave the arm with nothing to read.
    const kept = !blankStrings && (source[i] === '"' || /^r#*"/.test(source.slice(i, i + 8)));
    out += source.slice(last, i) + (kept ? raw : blanked);
    // In the probe a comment leaves whitespace, but a string, a template or a
    // pattern leaves a value behind, and blanking it too made the token before
    // `+"10" / 2` look like a unary plus, so the division read as a pattern
    // opener. A word character keeps that distinction without bringing any
    // delimiter back.
    const isComment = source.startsWith("//", i) || source.startsWith("/*", i);
    probe += source.slice(last, i) + (isComment ? blanked : raw.replace(/[^\n]/g, "x"));
    last = end;
    i = end;
  }
  return out + source.slice(last);
}

const rustSource = withoutComments(readFileSync(RUST_FILE, "utf8"), false, true);
/** Same file with the string literals blanked too, offsets preserved. EVERY
 *  declaration is looked up here rather than in `rustSource`: a message or a
 *  doc literal quoting `impl ErrorInfo for Example {` or `fn serialize` would
 *  otherwise be taken for the real thing. Bodies are then read from
 *  `rustSource` at the same offsets, literals intact, since they are the data
 *  this file compares. */
const rustWithoutStrings = withoutComments(readFileSync(RUST_FILE, "utf8"), true, true);
const tsSource = withoutComments(readFileSync(TS_FILE, "utf8"));

/** Offset of a declaration at module scope.
 *
 *  The same text nested in a block or another function is a different binding,
 *  and the one that matters is the module-level mapper `getErrorMessage`
 *  actually calls: a complete copy inside `if (false)`, placed earlier in the
 *  file, was the one read while the live mapper could be missing an arm.
 *  Anchored to the start of a line, where this file's top-level declarations
 *  sit; the Rust side needs no equivalent, its implementations being collected
 *  by `matchAll` rather than resolved to a first hit. */
function moduleIndexOf(source: string, declaration: string): number {
  if (source.startsWith(declaration)) return 0;
  const at = source.indexOf(`\n${declaration}`);
  return at === -1 ? -1 : at + 1;
}

/** A complete double-quoted literal, the form Rust and TypeScript share.
 *
 *  `.` excludes newlines here on purpose, so a literal broken across lines by a
 *  trailing backslash is refused rather than read. The two languages decode
 *  that continuation differently, Rust dropping the newline AND the indentation
 *  that follows where JavaScript drops only the newline, so identical spellings
 *  would carry different text at runtime while the comparisons below, which
 *  work on the literals as written, saw them as equal. Escapes that stay on one
 *  line are refused too, by `placeholdersOf`. */
const STRING_LITERAL = /^(?:"(?:[^"\\]|\\.)*"|r(#*)"[\s\S]*"\1)$/;

/** The text a literal denotes. A raw Rust literal holds it as written, an
 *  ordinary one needs its escapes decoded, and both sides are compared on this
 *  value rather than on their spelling: `r"Database error: {{detail}}"` and
 *  `"Database error: {{detail}}"` serialize exactly the same string. */
const unreadableLiterals: string[] = [];

/** Reserved i18next argument names whose Rust type cannot carry what the
 *  runtime needs of them. */
const reservedFieldTypes: string[] = [];

function literalValue(literal: string): string {
  const raw = /^r(#*)"([\s\S]*)"\1$/.exec(literal);
  if (raw) return raw[2];
  try {
    return JSON.parse(literal) as string;
  } catch {
    // `\x27` and `\u{27}` are valid in both languages and mean the same
    // apostrophe, but JSON knows neither, and decoding them here would need a
    // decoder per language rather than one shared: `\u0041` is a letter in
    // TypeScript and a syntax error in Rust. So an escape JSON cannot read is
    // reported as an unread literal instead of aborting the run, and whoever
    // introduces one decides how it should be compared.
    unreadableLiterals.push(`${literal} carries an escape this guard cannot decode`);
    // Distinct from every readable literal, so no comparison downstream can
    // silently succeed on it while the anomaly above goes unread.
    return `\u0000unreadable:${unreadableLiterals.length}`;
  }
}

/** Index just past the token starting at `i`, when that token is one whose
 *  contents must not be scanned for delimiters: a string literal, a line
 *  comment or a block comment. Returns -1 when `i` starts none of them.
 *
 *  Rust char literals are deliberately not handled: `'` also opens a lifetime
 *  (`&'static str`), and telling the two apart is not worth it while no arm
 *  contains a char literal. One introduced later cannot slip through silently,
 *  it would break the shape checks below. */
/** True when the `/` at `at` opens a regular expression rather than dividing.
 *  Decided on the token before it, the usual heuristic: after a value, a name
 *  or a closing bracket a slash divides; after an operator, an opening bracket
 *  or a keyword it opens a pattern.
 *
 *  The keyword list lives inside the function on purpose: the sources are
 *  built at module load, before any `const` below them is initialized, and a
 *  outer binding would fail on the first slash it met. */
function opensRegex(src: string, at: number): boolean {
  const keywords = [
    "return",
    "typeof",
    "instanceof",
    "in",
    "of",
    "new",
    "delete",
    "void",
    "case",
    "do",
    "else",
    "yield",
    "await",
    "throw",
    "default",
  ];
  let i = at - 1;
  while (i >= 0 && /\s/.test(src[i])) i--;
  if (i < 0) return true;
  if (src[i] === "]") return false;
  if (src[i] === ")") {
    // `if (ready) /re/.test(v)` opens a pattern where `(a + b) / c` divides.
    // The word in front of the matching opening parenthesis tells them apart.
    let depth = 0;
    let j = i;
    for (; j >= 0; j--) {
      if (src[j] === ")") depth++;
      else if (src[j] === "(") {
        depth--;
        if (depth === 0) break;
      }
    }
    if (j < 0) return false;
    let k = j - 1;
    while (k >= 0 && /\s/.test(src[k])) k--;
    let word = /[\p{ID_Continue}$]+$/u.exec(src.slice(0, k + 1))?.[0] ?? "";
    // Qualified, it is a call and its result a value: `calculator.if(v) / 2`
    // divides. Same rule as for a bare identifier below.
    if (
      src
        .slice(0, k + 1 - word.length)
        .trimEnd()
        .endsWith(".")
    )
      return false;
    // `for await (…)` puts `await` in front of the parenthesis: the prefix is
    // the pair, and the loop body may open with a pattern like any other.
    if (word === "await") {
      let before = k - word.length;
      while (before >= 0 && /\s/.test(src[before])) before--;
      word = /[\p{ID_Continue}$]+$/u.exec(src.slice(0, before + 1))?.[0] ?? "";
    }
    return ["if", "while", "for", "with"].includes(word);
  }
  // Postfix operators leave a value behind, so what follows them divides:
  // `count++ / total`, and `maybeCount! / total` in TypeScript. The `!` is
  // ambiguous on its own, prefix negation reading the other way, so the token
  // before it decides, which is the same question one character to the left.
  if ((src[i] === "+" || src[i] === "-") && src[i - 1] === src[i]) return false;
  if (src[i] === "!") return opensRegex(src, i);
  // Identifier characters, not ASCII words: `π / 2` divides, and reading the
  // Greek letter as an operator turned the division into a pattern opener on
  // TypeScript the formatter and the type checker both accept.
  if (/[\p{ID_Continue}$]/u.test(src[i])) {
    const word = /[\p{ID_Continue}$]+$/u.exec(src.slice(0, i + 1))?.[0] ?? "";
    // A member access is a value whatever the property is called: `obj.default
    // / total` divides where `export default /re/` opens a pattern. Same for
    // `obj.in`, `obj.of` and the rest, all valid property names.
    const before = src.slice(0, i + 1 - word.length).trimEnd();
    if (before.endsWith(".")) return false;
    return keywords.includes(word);
  }
  return true;
}

function skipOpaque(src: string, i: number, nestedBlocks = false, cleaned?: string): number {
  // Rust character literals: `'"'` and `` '`' `` hold a delimiter that would
  // otherwise open a literal running through the rest of the file. Matched as a
  // complete `'x'`, which a lifetime never is, `'static` having no closing
  // quote after its first character.
  if (nestedBlocks && src[i] === "'") {
    const literal = /^'(?:\\.|[^\\'])'/.exec(src.slice(i, i + 12));
    if (literal) return i + literal[0].length;
  }
  // Rust raw strings, `r"…"` through `r##"…"##`: the quotes inside them are
  // literal text, so taking the first one for the end leaves the rest of the
  // literal exposed to every search below. Only Rust has them, hence the flag.
  if (nestedBlocks && src[i] === "r") {
    const opener = /^r(#*)"/.exec(src.slice(i, i + 64));
    if (opener) {
      const close = `"${opener[1]}`;
      const end = src.indexOf(close, i + opener[0].length);
      if (end === -1) throw new Error(`unterminated raw string at offset ${i}`);
      return end + close.length;
    }
  }
  // Template literals are stepped over like strings and blanked like comments,
  // nothing here reading one. Their `${…}` holes have to be followed though:
  // stopping at the first backtick would take a nested template's opening one
  // for the closing delimiter and hand its contents back as live code.
  if (src[i] === "`") {
    for (let j = i + 1; j < src.length; j++) {
      if (src[j] === "\\") {
        j++;
        continue;
      }
      if (src[j] === "`") return j + 1;
      if (src.startsWith("${", j)) {
        // Scanned here rather than through `closeOf`, which drops the regex
        // handling for want of a cleaned source: a pattern holding a backtick
        // would be read as a nested template opener and eat the real
        // terminator. Inside a hole the surrounding text is the best context
        // the heuristic can get.
        let depth = 1;
        let k = j + 2;
        // The probe is carried on rather than handing the raw source over:
        // inside `${+"10" / 2}` the string has to leave the same value mark it
        // leaves outside, or the division reads as a pattern opener again.
        let inner = (cleaned ?? src.slice(0, i)) + src.slice(i, k);
        while (k < src.length && depth > 0) {
          const opaque = skipOpaque(src, k, nestedBlocks, inner);
          if (opaque !== -1) {
            const isComment = src.startsWith("//", k) || src.startsWith("/*", k);
            inner += src.slice(k, opaque).replace(/[^\n]/g, isComment ? " " : "x");
            k = opaque;
            continue;
          }
          if (src[k] === "{") depth++;
          else if (src[k] === "}") depth--;
          inner += src[k];
          k++;
        }
        j = k - 1;
      }
    }
    throw new Error(`unterminated template literal at offset ${i}`);
  }
  // Single quotes open a string in TypeScript, and the formatter keeps them
  // exactly when the text holds a double quote, `const quote = '"';` being what
  // it writes: the inner quote would otherwise open a literal of its own.
  // Never in Rust, where `'` starts a lifetime or the character literal handled
  // above. Blanked rather than kept, since only double-quoted literals are read
  // as data here.
  if (src[i] === '"' || (!nestedBlocks && src[i] === "'")) {
    const quote = src[i];
    for (let j = i + 1; j < src.length; j++) {
      if (src[j] === "\\") j++;
      else if (src[j] === quote) return j + 1;
    }
    throw new Error(`unterminated string literal at offset ${i}`);
  }
  if (src.startsWith("//", i)) {
    const newline = src.indexOf("\n", i);
    return newline === -1 ? src.length : newline;
  }
  if (src.startsWith("/*", i)) {
    // Rust nests block comments, TypeScript does not. Applying Rust's rule to
    // TypeScript runs the scan past the real `*/` on any JSDoc that merely
    // mentions the opener, which either blanks live code or reports the file
    // unterminated: a valid frontend change would fail CI.
    if (!nestedBlocks) {
      const close = src.indexOf("*/", i + 2);
      if (close === -1) throw new Error(`unterminated block comment at offset ${i}`);
      return close + 2;
    }
    let depth = 0;
    for (let j = i; j < src.length; j++) {
      if (src.startsWith("/*", j)) {
        depth++;
        j++;
      } else if (src.startsWith("*/", j)) {
        depth--;
        j++;
        if (depth === 0) return j + 1;
      }
    }
    throw new Error(`unterminated block comment at offset ${i}`);
  }
  // A regular expression is not code either, and its delimiters are not string
  // delimiters: `const quote = /"/;` would otherwise open a literal running to
  // the next quote in the file and end in `unterminated string literal` on a
  // perfectly valid frontend change. TypeScript only, Rust having no such
  // literal.
  // Only while blanking, where `cleaned` holds the source already scanned, its
  // strings and comments blanked. Looking back at the raw source instead let a
  // parenthesis inside a string, `if (String(")")) /"/…`, break the match and
  // the slash read as a division. Everywhere else the regexes are blanked
  // already, so a slash can only divide.
  if (!nestedBlocks && cleaned !== undefined && src[i] === "/" && opensRegex(cleaned, i)) {
    for (let j = i + 1; j < src.length; j++) {
      if (src[j] === "\\") {
        j++;
        continue;
      }
      if (src[j] === "[") {
        while (j < src.length && src[j] !== "]" && src[j] !== "\n") {
          if (src[j] === "\\") j++;
          j++;
        }
        continue;
      }
      if (src[j] === "/") return j + 1;
      if (src[j] === "\n") break;
    }
    throw new Error(`unterminated regular expression at offset ${i}`);
  }
  return -1;
}

/** Offset of the delimiter closing the one at `open`. */
function closeOf(src: string, open: number, rust = false): number {
  const closing: Record<string, string> = { "(": ")", "[": "]", "{": "}" };
  const stack: string[] = [];
  for (let i = open; i < src.length;) {
    const skipped = skipOpaque(src, i, rust);
    if (skipped !== -1) {
      i = skipped;
      continue;
    }
    const char = src[i];
    if (closing[char]) stack.push(closing[char]);
    else if (char === ")" || char === "]" || char === "}") {
      if (stack.pop() !== char) throw new Error(`unbalanced ${char} at offset ${i}`);
      if (stack.length === 0) return i;
    }
    i++;
  }
  throw new Error(`unbalanced delimiter opened at offset ${open}`);
}

/** Scans from `from` to `end`, stepping over strings, comments and nested
 *  groups, and returns the first offset where `stop` says to halt, or `end`
 *  when it never does.
 *  Every scan below shares this walk, so all of them treat a comma inside a
 *  string or a nested tuple the same way. */
function scanTopLevel(
  src: string,
  from: number,
  end: number,
  stop: (at: number) => boolean,
  rust = false,
): number {
  for (let i = from; i < end;) {
    const skipped = skipOpaque(src, i, rust);
    if (skipped !== -1) {
      i = skipped;
      continue;
    }
    if (stop(i)) return i;
    if ("([{".includes(src[i])) {
      i = closeOf(src, i, rust) + 1;
      continue;
    }
    i++;
  }
  return end;
}

/** Top-level elements of the group whose opening delimiter is at `open`. */
function splitTopLevel(src: string, open: number, rust = false): string[] {
  const end = closeOf(src, open, rust);
  const parts: string[] = [];
  let start = open + 1;
  for (let i = start; i < end;) {
    const comma = scanTopLevel(src, i, end, (at) => src[at] === ",", rust);
    if (comma === end) break;
    parts.push(src.slice(start, comma));
    start = comma + 1;
    i = comma + 1;
  }
  // A trailing comma leaves an empty tail; a group with no elements leaves
  // nothing at all. Neither is an element.
  const tail = src.slice(start, end);
  if (tail.trim()) parts.push(tail);
  return parts.map((part) => part.trim());
}

/** Anomalies in the frontend path between an AppError and the text displayed.
 *
 *  Every check on the switch assumes two things this file never looked at.
 *  That `getErrorMessage` still routes an AppError through `translateAppError`:
 *  returning `error.message` directly compiles, keeps every arm in place, and
 *  hands the user the Rust template again, placeholders and all, which is the
 *  defect this whole file exists for. And that `interp` still coerces a value
 *  into what i18next will substitute: it is the callee every arm passes its
 *  values through, and this file takes calling it as proof the value arrives
 *  intact.
 *
 *  Both are pinned by shape rather than executed. Reading the source is what
 *  this guard does; running the mapper would mean standing up i18next and its
 *  resources, and a helper of two lines is cheaper to pin than to host. A
 *  legitimate rewrite of either one fails here and is confirmed by hand. */
function displayPathWiring(): string[] {
  const flat = (text: string) => text.replace(/\s+/g, " ").trim();
  const anomalies: string[] = [];

  // The `i18n` the arms call has to be the instance `i18nextWiring` inspects.
  // Repointed at any other module exposing a `t`, every arm below still reads
  // correctly while the messages come from something unconfigured: raw keys,
  // or placeholders never substituted. i18next's default export IS that
  // singleton, and so is the entry module's, which re-exports it.
  const binding = /^import\s+(\w+)\s+from\s*"([^"]+)"/m.exec(
    [...tsSource.matchAll(/^import\s+\w+\s+from\s*"[^"]+"/gm)].find((found) =>
      /^import\s+i18n\s/.test(found[0]),
    )?.[0] ?? "",
  );
  if (!binding) anomalies.push(`${TS_FILE} no longer imports \`i18n\``);
  else if (!["i18next", "@/i18n", "../i18n"].includes(binding[2])) {
    anomalies.push(`${TS_FILE} binds \`i18n\` to ${binding[2]}, not the configured instance`);
  } else if (binding[2] !== "i18next") {
    // Through the entry module, what it exports by default has to be the very
    // instance it initialises. Re-exporting another one leaves `i18nextWiring`
    // validating a singleton nobody calls, while every arm here reaches an
    // instance with no resources: raw keys, or the Rust template again.
    const entry = withoutComments(readFileSync(I18N_ENTRY, "utf8"), false, false);
    const initialised = /import\s+(\w+)\s+from\s*"i18next"/.exec(entry);
    const exported = /^export\s+default\s+(\w+)\s*;/m.exec(entry);
    if (!exported || !initialised || exported[1] !== initialised[1]) {
      anomalies.push(`${I18N_ENTRY} no longer exports by default the instance it initialises`);
    }
  }

  // The guard that decides whether the mapping runs at all, read like `interp`
  // below: repointed at another module, or narrowed so it rejects what the
  // backend sends, `getErrorMessage` falls through to its generic-object
  // branch and returns the raw Rust template. Every kind assertion here would
  // still pass while the user reads `{{detail}}` again, the very defect #97
  // fixed.
  const guardImport = /^import\s*\{([^}]*)\}\s*from\s*"([^"]+)"/m.exec(
    [...tsSource.matchAll(/^import\s*\{[^}]*\}\s*from\s*"[^"]+"/gm)].find((found) =>
      /\bisAppError\b/.test(found[0]),
    )?.[0] ?? "",
  );
  // The member actually bound, not the local name: `import
  // { rejectsBackendErrors as isAppError }` leaves the branch below reading
  // exactly as expected while the guard it calls is another function entirely,
  // and the one this file goes on to inspect is never used.
  const boundToGuard = (guardImport?.[1] ?? "")
    .split(",")
    .some((entry) => entry.trim() === "isAppError");
  if (!guardImport) anomalies.push(`${TS_FILE} no longer imports \`isAppError\``);
  else if (!["@/types", "../types"].includes(guardImport[2])) {
    anomalies.push(`${TS_FILE} binds \`isAppError\` to ${guardImport[2]}, not the shared guard`);
  } else if (!boundToGuard) {
    anomalies.push(`${TS_FILE} binds \`isAppError\` to another export: ${guardImport[1].trim()}`);
  } else {
    const guardSource = withoutComments(readFileSync(GUARD_FILE, "utf8"));
    const guardAt = moduleIndexOf(guardSource, "export function isAppError(err: unknown): err is ");
    const guard =
      guardAt === -1
        ? null
        : /^export function isAppError\(err: unknown\): err is \w+ \{([\s\S]*?)\n\}/.exec(
            guardSource.slice(guardAt),
          );
    if (!guard) anomalies.push(`no \`isAppError\` in ${GUARD_FILE} to read`);
    else if (
      flat(guard[1]) !==
      'return ( typeof err === "object" && err !== null && "kind" in err && "message" in err && ' +
        'typeof (err as { kind: unknown }).kind === "string" && ' +
        'typeof (err as { message: unknown }).message === "string" );'
    ) {
      anomalies.push(`isAppError no longer accepts what the backend sends: ${flat(guard[1])}`);
    }
  }

  const interpAt = moduleIndexOf(tsSource, "function interp(value: unknown): string {");
  const interp =
    interpAt === -1
      ? null
      : /^function interp\(value: unknown\): string \{([\s\S]*?)\n\}/.exec(
          tsSource.slice(interpAt),
        );
  if (!interp) anomalies.push("no `interp` helper to read");
  else if (flat(interp[1]) !== 'return value == null ? "" : String(value);') {
    anomalies.push(`interp no longer coerces the value as this guard assumes: ${flat(interp[1])}`);
  }

  // The switch reads `kind`, and nothing so far said which argument that name
  // is bound to. `(_kind: string, args: …, kind = "database")` compiles, keeps
  // the two-argument call valid, and makes every error take the `database` arm
  // while all the clauses stay in place and readable.
  const mapperAt = moduleIndexOf(tsSource, "function translateAppError(");
  const mapper =
    mapperAt === -1
      ? null
      : /^function translateAppError\(([\s\S]*?)\): string \| null \{/.exec(
          tsSource.slice(mapperAt),
        );
  if (!mapper) anomalies.push("no `translateAppError` signature to read");
  else if (flat(mapper[1]) !== "kind: string, args: Record<string, unknown>") {
    anomalies.push(`translateAppError no longer takes (kind, args): ${flat(mapper[1])}`);
  }

  // Same reason as the mapper's own signature, one level up: a parameter named
  // `translateAppError`, defaulted, shadows the module helper while every
  // two-argument call site keeps using the default and the pinned branch below
  // stays textually identical.
  const displayAt = moduleIndexOf(tsSource, "export function getErrorMessage(");
  const display =
    displayAt === -1
      ? null
      : /^export function getErrorMessage\(([\s\S]*?)\): string \{/.exec(tsSource.slice(displayAt));
  if (!display) anomalies.push("no `getErrorMessage` signature to read");
  else if (flat(display[1]) !== "error: unknown, fallback: string") {
    anomalies.push(`getErrorMessage no longer takes (error, fallback): ${flat(display[1])}`);
  }

  const at = moduleIndexOf(tsSource, "export function getErrorMessage(");
  if (at === -1) anomalies.push("no `getErrorMessage` to read");
  else {
    const open = tsSource.indexOf("{", at);
    const body = tsSource.slice(open, closeOf(tsSource, open) + 1);
    // The branch must be the FIRST thing the function does. An earlier one on
    // the same shape (`if (isAppError(error) && error.kind === "…") return
    // error.message;`) leaves this one untouched further down, so looking for
    // it anywhere in the body would still find it while that kind reaches the
    // user as the raw template.
    const routed =
      "{ if (isAppError(error)) { " +
      "return translateAppError(error.kind, error.args ?? {}) ?? error.message; }";
    if (!flat(body).startsWith(routed)) {
      anomalies.push(
        "getErrorMessage no longer opens by routing an AppError through translateAppError",
      );
    }
  }
  return anomalies;
}

/** Placeholder names a message template interpolates, alongside any `{{…}}`
 *  this file cannot read as a plain name.
 *
 *  i18next trims what it finds between the braces, so `{{ name }}` interpolates
 *  exactly like `{{name}}`, and its formatter syntax (`{{count, number}}`) is a
 *  third shape. Recognizing only `{{name}}` would read a template using any of
 *  the others as carrying NO placeholder: pairing it with `ErrorArgs::None {}`
 *  and an arm passing no values would then satisfy every assertion here while
 *  the user still reads the raw `{{ name }}`. So the braces are matched the way
 *  i18next matches them, and whatever is not a bare name is reported instead of
 *  quietly counting for nothing. */
function placeholdersOf(
  template: string,
  decoded = false,
): { names: string[]; malformed: string[] } {
  const names = new Set<string>();
  const malformed: string[] = [];
  for (const found of template.matchAll(/\{\{([\s\S]*?)\}\}/g)) {
    const inner = found[1].trim();
    if (/^[\p{ID_Continue}]+$/u.test(inner)) names.add(inner);
    else malformed.push(found[0]);
  }
  // An escape is refused outright rather than decoded. `"\\u{7b}\\u{7b}name…"`
  // reaches i18next as `{{name}}` in both languages while the source carries no
  // adjacent brace, so the scan above would read no placeholder at all and a
  // template paired with `ErrorArgs::None {}` would satisfy everything. Nothing
  // here needs an escape today; one that does has to be read on purpose.
  if (!decoded && template.includes("\\")) {
    malformed.push("an escape sequence this guard does not decode");
  }
  // A lone delimiter matches nothing above and would count as no placeholder
  // at all: `"Service {{id is unavailable"` paired with `ErrorArgs::None` and
  // an arm passing no values satisfies every assertion, and the user reads the
  // stray `{{id`. What is left once the complete placeholders are removed must
  // carry no delimiter.
  const rest = template.replace(/\{\{[\s\S]*?\}\}/g, "");
  if (rest.includes("{{") || rest.includes("}}")) malformed.push("an unmatched {{ or }}");
  return { names: [...names].sort(), malformed };
}

/** Source range of an impl this guard read, used to tell an `error_info` it
 *  covers from one it never saw. */
interface ImplSpan {
  owner: string;
  /** The trait implemented, `ErrorInfo` or `Serialize`. */
  trait: string;
  /** Behind `#[cfg(test)]`: read so its method counts as covered, but its arms
   *  emit nothing a user can see and stay out of every comparison. */
  testOnly: boolean;
  /** The path as written, to tell homonyms from two modules apart. */
  path: string;
  start: number;
  end: number;
}

interface RustArm {
  /** The enum the `impl ErrorInfo` block is written for. */
  owner: string;
  /** Variant name, for failure messages only. */
  variant: string;
  /** The arm's pattern, whose binding a delegation must call. */
  pattern: string;
  expression: string;
}

/** Every arm of every `match self` that can produce a kind: the `impl
 *  ErrorInfo` blocks, and `impl Serialize for AppError`.
 *
 *  The Serialize match is the real entry point, the one that turns an AppError
 *  into the `(kind, message, args)` triple the frontend receives. Each of its
 *  arms delegates to an `error_info` today, but one building a tuple inline
 *  would emit a kind no `impl ErrorInfo` carries: reading only the ErrorInfo
 *  blocks would leave that kind out of the comparison, and this guard would
 *  pass on the very thing it looks for. The Serialize arms go through the same
 *  classifier as the rest.
 *
 *  Arms are cut by scanning the match body end to end rather than by matching
 *  each one: an arm written in an unforeseen shape then surfaces as an arm
 *  this file cannot classify, instead of being swallowed by its neighbour and
 *  disappearing from the comparison. */
function rustArms(): { arms: RustArm[]; spans: ImplSpan[] } {
  const arms: RustArm[] = [];
  const spans: ImplSpan[] = [];
  // `Serialize` is narrowed to AppError: every check here understands that one
  // serializer and no other. A manual `Serialize` for some helper in this
  // module is a legitimate thing to write, and matching it would demand a
  // single `match self` in its method, read its arms as error triples, or
  // report its type as unreachable, turning this guard red over code that maps
  // nothing. `ErrorInfo` stays open, every implementation of it counting.
  // The trait may be written qualified, `impl serde::Serialize for AppError`
  // or `impl crate::error::ErrorInfo for TeamError`, which serializes and
  // implements exactly the same. Only the last path segment identifies it.
  // Owner and payload paths may be qualified on both sides: `impl ErrorInfo for
  // crate::infra::error::InfraError` implements exactly the same trait for
  // exactly the same type. Only the last segment names it.
  for (const impl of implementationHeaders()) {
    // A `#[cfg(test)]` implementation ships with no build: its kinds never reach
    // a user, and demanding a frontend arm for them, or reporting it
    // unreachable, would fail the suite over a fixture. Platform conditions are
    // kept, those do ship.
    // The whole stack, not the last one and not a fixed window before the item:
    // `#[cfg(test)] #[allow(dead_code)] impl` gates just as surely, and so does
    // a `cfg` sitting behind a long doc comment, which Rust still applies.
    const testOnly =
      gatedToTests(attributeStack(rustWithoutStrings, impl.index)) || insideTestModule(impl.index);
    // A test-only serializer is not read at all. It may write a snapshot string
    // rather than the triple, which is valid where it lives and reaches no
    // frontend, and holding it to the production shape below would throw on a
    // serializer that cannot ship. Its arms carry no kind a user can see, the
    // shipped serializer beside it carrying those.
    if (testOnly && impl.trait === "Serialize") continue;
    const path = impl.owner;
    const written = path.split("::").pop() as string;
    // Aliases are resolved on this side as well as on the payload side, or a
    // type aliased in both places would look dead here and missing there.
    // Every target, as on the payload side: an implementation written against
    // a `cfg`-split alias covers each type the alias names, one per platform,
    // and collapsing it to the first would report the others without one.
    const owners = resolveAliasAll(written);
    // The first names the implementation in messages and in its arms; every
    // one of them is recorded as implemented, since the single `impl` covers
    // each type the alias names.
    const owner = owners[0];
    const trait = impl.trait;
    const implOpen = impl.open;
    const implEnd = closeOf(rustSource, implOpen, true);
    const scope = modulePathAt(impl.index);
    for (const implemented of owners) {
      spans.push({
        owner: implemented,
        trait,
        testOnly,
        path: scope ? `${scope}::${path}` : path,
        start: implOpen,
        end: implEnd,
      });
    }
    const body = rustSource.slice(implOpen, implEnd + 1);

    // The match to read is the one inside the impl's method, and there must be
    // exactly one. Taking "the first `match self` in the impl" instead would
    // silently switch to any match placed before it: one returning well-formed
    // tuples for already-mapped kinds classifies without complaint, while the
    // real match, and any new kind in it, is never read at all.
    // Searched on a copy with the string literals blanked: `#[doc = "fn
    // error_info …"]` would otherwise be the hit, and the delimiter scan would
    // start inside an opaque token. Blanking keeps every offset, so the
    // position found still points into `body`, literals intact.
    // Exactly one definition, as with `match self` below. Two of them behind
    // mutually exclusive `cfg` attributes compile, only one surviving per
    // target, but the second would go unread while `unreadErrorInfo` counts it
    // covered for lying inside this impl: its kinds would never be compared.
    const searchableImpl = rustWithoutStrings.slice(implOpen, implEnd + 1);
    const methods = [...searchableImpl.matchAll(/\bfn (error_info|serialize)\b/g)].filter(
      (found) => {
        const after = scanTopLevel(
          searchableImpl,
          found.index,
          searchableImpl.length,
          (at) => "{;".includes(searchableImpl[at]),
          true,
        );
        return searchableImpl[after] === "{";
      },
    );
    if (methods.length !== 1) {
      throw new Error(
        `expected exactly one \`error_info\` or \`serialize\` definition in the impl for \`${owner}\`, found ${methods.length}`,
      );
    }
    const method = methods[0];
    const methodOpen = scanTopLevel(
      body,
      method.index,
      body.length,
      (at) => body[at] === "{",
      true,
    );
    const methodEnd = closeOf(body, methodOpen, true);
    // Counted on a copy with the string literals blanked as well: a template
    // legitimately containing the text `match self {` would otherwise count as
    // a second one and get the method rejected. Blanking keeps every offset,
    // so the position found still points into `body`, literals intact.
    const searchable = rustWithoutStrings.slice(implOpen + methodOpen, implOpen + methodEnd);
    const found = [...searchable.matchAll(/\bmatch self\s*\{/g)];
    if (found.length !== 1) {
      throw new Error(
        `expected exactly one \`match self\` in \`${owner}\`'s method, found ${found.length}`,
      );
    }
    const open = methodOpen + found[0].index + found[0][0].length - 1;
    const end = closeOf(body, open, true);

    // In an `error_info`, the match must BE the body. A conditional return
    // before it, or another tuple returned after it, emits a kind this file
    // never reads while the single-match check above still passes and
    // `unreadErrorInfo` still counts the method as covered. `serialize` is
    // excluded: it binds the match result and writes it out, and its body is
    // pinned whole by `serializationWiring`.
    if (method[1] === "error_info") {
      const outside =
        body.slice(methodOpen + 1, methodOpen + found[0].index) + body.slice(end + 1, methodEnd);
      if (!isTrailingNoise(outside)) {
        throw new Error(
          `\`${owner}\`'s error_info runs code outside its match: ${outside.trim().slice(0, 60)}`,
        );
      }
    }

    let i = open + 1;
    while (i < end) {
      const arrow = scanTopLevel(body, i, end, (at) => body.startsWith("=>", at), true);
      if (arrow === end) {
        const rest = body.slice(i, end).trim();
        if (rest) throw new Error(`unparsed tail in \`${owner}\`'s match: ${rest.slice(0, 60)}`);
        break;
      }
      // An arm may carry outer attributes; they are not part of the pattern and
      // would hide the binding a delegation has to call.
      let pattern = body.slice(i, arrow).trim();
      // An arm may be gated too: `#[cfg(test)] Self::Fixture(e) => …` ships
      // nowhere, and letting it delegate would demand an implementation that is
      // deliberately left out.
      let armTestOnly = false;
      for (;;) {
        const attribute = /^#\[[\s\S]*?\]\s*/.exec(withoutComments(pattern, true, true));
        if (!attribute) break;
        if (gatedToTests(/^(?:#\[[^\]]*\]\s*)*/.exec(pattern)?.[0] ?? "")) armTestOnly = true;
        pattern = pattern.slice(attribute[0].length);
      }
      const comma = scanTopLevel(body, arrow + 2, end, (at) => body[at] === ",", true);
      const variant = /^(?:Self|[\p{ID_Continue}:]+)::([\p{ID_Continue}]+)/u.exec(pattern);
      // A test-only implementation is still walked, so its method counts as
      // covered, but its arms emit nothing a user sees and stay out of the
      // comparisons. The walk has to go on: skipping the step below would spin
      // on the same arm forever.
      if (!testOnly && !armTestOnly) {
        arms.push({
          owner,
          variant: variant ? variant[1] : pattern.slice(0, 40),
          pattern,
          expression: body.slice(arrow + 2, comma).trim(),
        });
      }
      i = comma + 1;
    }
  }
  return { arms, spans };
}

/** Implementations whose last path segment collides with another's.
 *
 *  Reachability and delegation are matched on that last segment, so two
 *  `ServiceError` from different modules would merge: an implementation no
 *  `AppError` variant reaches would pass for reachable, its kinds would go on
 *  counting as emitted, and removing their stale arms would fail. Rust forbids
 *  two implementations of one trait for one type, so a shared last segment
 *  always means two distinct types. Refused rather than resolved: telling apart
 *  which `ServiceError` an unqualified path names is guesswork from the text.
 */
function collidingPaths(spans: ImplSpan[]): string[] {
  const byName = new Map<string, string[]>();
  // `ErrorInfo` implementations only: several `Serialize for AppError` behind
  // mutually exclusive `cfg` attributes are legitimate, and every one of them
  // is read and checked by `serializationWiring`. Reachability, which is what
  // the merge would corrupt, concerns the payload types alone.
  // Serializer spans only are exempt: `AppError` could itself carry an
  // `ErrorInfo` implementation, and excluding it by name would let that helper
  // add kinds to the emitted set without the serializer ever using them.
  for (const span of spans.filter((entry) => entry.trait === "ErrorInfo" && !entry.testOnly)) {
    byName.set(span.owner, [...(byName.get(span.owner) ?? []), span.path]);
  }
  // Two implementations written the SAME way are mutually exclusive `cfg`
  // variants of one type, which is legitimate; two spellings under one name are
  // two types this file cannot tell apart.
  return [...byName]
    .map(([owner, paths]) => [owner, [...new Set(paths)]] as const)
    .filter(([, paths]) => paths.length > 1)
    .map(([owner, paths]) => `${owner} is written as ${paths.join(" and ")}`)
    .sort();
}

/** Whether `offset` sits inside a `#[cfg(test)] mod …` block. A fixture is
 *  often placed in the test module rather than carrying the attribute itself,
 *  and it ships no further for it. */
/** Start and end of every `#[…]` in a source, found by scanning forward so the
 *  brackets are matched by the same reader as everywhere else. Memoised: the
 *  scan runs once per source, and the two this file reads never change. */
const attributeSpansCache = new Map<string, [number, number][]>();

function attributeSpans(source: string): [number, number][] {
  const cached = attributeSpansCache.get(source);
  if (cached) return cached;
  const spans: [number, number][] = [];
  for (const found of source.matchAll(/#!?\[/g)) {
    const open = found.index + found[0].length - 1;
    const close = closeOf(source, open, true);
    if (close !== -1) spans.push([found.index, close + 1]);
  }
  attributeSpansCache.set(source, spans);
  return spans;
}

/** The attributes attached to the item starting at `at`: every `#[…]` chained
 *  back contiguously, whitespace between them included. Slicing a fixed window
 *  before the item and anchoring a pattern to its end would drop a `cfg` that a
 *  long doc comment pushes further up, and Rust applies it all the same. */
function attributeStack(source: string, at: number): string {
  const spans = attributeSpans(source);
  let start = at;
  for (;;) {
    const previous = spans
      .filter((span) => span[1] <= start && source.slice(span[1], start).trim() === "")
      .pop();
    if (!previous) return source.slice(start, at);
    start = previous[0];
  }
}

function insideTestModule(offset: number, source: string = rustWithoutStrings): boolean {
  // The whole stack, not the attribute touching `mod`: `#[cfg(test)]
  // #[allow(dead_code)] mod tests` gates just as surely, and its fixtures
  // would otherwise be harvested as production.
  for (const found of source.matchAll(/((?:#\[[^\]]*\]\s*)+)mod\s+\w+\s*\{/g)) {
    if (!gatedToTests(found[1])) continue;
    const open = found.index + found[0].length - 1;
    if (offset > open && offset < closeOf(source, open, true)) return true;
  }
  return false;
}

/** 1-based line of `offset`, for failure messages. */
function lineOf(offset: number): number {
  let line = 1;
  for (let i = 0; i < offset; i++) if (rustSource[i] === "\n") line++;
  return line;
}

/** Ways a source can implement `ErrorInfo` without writing the method: a
 *  derive or attribute macro naming the trait, and a function-like macro whose
 *  name says it writes one. Nothing here can read what expansion produces, so
 *  it is reported rather than passed over: a delegating arm reaching such an
 *  implementation still reads as covered, and its kinds would be missing from
 *  every comparison with nothing to say so. */
function macroWrittenImplementations(code: string): string[] {
  const found: string[] = [];
  // Every derive, not the first one: a test-only one earlier in the file would
  // otherwise stand for a shipped one below it, and the kinds that second
  // derive writes would go missing with nothing to say so.
  for (const derive of code.matchAll(
    /#\[(?:derive\s*\([^)]*\bErrorInfo\b[^)]*\)|\w*ErrorInfo\w*)\]/g,
  )) {
    if (insideTestModule(derive.index, code)) continue;
    if (gatedToTests(attributeStack(code, derive.index))) continue;
    found.push("ErrorInfo implemented by a derive this guard cannot read");
    break;
  }
  // Any invocation naming the trait, whatever the macro is called:
  // `impl_error!(ErrorInfo for NestedError { … })` writes one just as surely as
  // a macro whose own name says so, and conditioning detection on the spelling
  // reads the file, finds no method, and reports nothing.
  for (const invocation of code.matchAll(/\b(\w+)\s*!\s*[([{]/g)) {
    const open = invocation.index + invocation[0].length - 1;
    const close = closeOf(code, open, true);
    const arguments_ = close === -1 ? "" : code.slice(open, close + 1);
    // Inside a test-only module it writes nothing that ships, and refusing it
    // would block a trait assertion such as `assert_impl_all!(AppError:
    // ErrorInfo)`, which implements nothing to begin with.
    if (
      insideTestModule(invocation.index, code) ||
      gatedToTests(attributeStack(code, invocation.index))
    )
      continue;
    if (/\bErrorInfo\b/.test(arguments_) || /error_info/i.test(invocation[1])) {
      found.push(`ErrorInfo implemented by \`${invocation[1]}!\`, which this guard cannot read`);
      break;
    }
  }
  return found;
}

/** `error_info` definitions no impl above covers.
 *
 *  A delegating arm (`Self::Infra(e) => e.error_info()`) is skipped on the
 *  assumption that the kinds it forwards to are collected from the impl that
 *  defines the method. The assumption has to be checked rather than trusted: an
 *  impl header the pattern above does not match (a qualified path, a generic, a
 *  wrapper type) or an inherent `error_info` outside any trait impl would keep
 *  its kinds out of the comparison entirely, and every assertion below would
 *  still pass while the frontend has no arm for a single one of them.
 *
 *  So every `error_info` carrying a BODY must sit inside an impl just read. The
 *  trait's own declaration ends in `;` and defines nothing. */
function unreadErrorInfo(spans: ImplSpan[]): string[] {
  const unread: string[] = [];
  // `error.rs` first, and by the same rule as its children: an implementation
  // written by a macro here leaves no method for the scan of this file either,
  // and the delegating arm that reaches it still reads as covered, so every
  // nested kind would vanish while the reachability check stays satisfied.
  for (const found of macroWrittenImplementations(rustWithoutStrings)) {
    unread.push(`${RUST_FILE}: ${found}`);
  }
  for (const found of rustWithoutStrings.matchAll(/\bfn error_info\b/g)) {
    const afterSignature = scanTopLevel(
      rustSource,
      found.index,
      rustSource.length,
      (at) => rustSource[at] === "{" || rustSource[at] === ";",
      true,
    );
    if (rustSource[afterSignature] !== "{") continue;
    if (spans.some((span) => found.index > span.start && found.index < span.end)) continue;
    // Inside an implementation of another crate's trait of the same name: the
    // method belongs to that trait, not to this module's, and reading it as an
    // unread `error_info` would fail the suite over unrelated code.
    if (
      foreignImplementations.some(
        (open) => found.index > open && found.index < closeOf(rustSource, open, true),
      )
    )
      continue;
    unread.push(
      `${RUST_FILE}:${lineOf(found.index)}: \`error_info\` defined outside every impl read here`,
    );
  }
  // `ErrorInfo` is private to this module, so an implementation of it lives in
  // this file or in a submodule of it. An `error_info` anywhere else in the
  // crate is an inherent method or a submodule this file never opens, and
  // either one carries its kinds past every check below.
  // Files a `#[cfg(test)] mod x;` brings in ship with no build, exactly like an
  // implementation gated inline. Their module declarations are scanned across
  // the crate, since the gate lives in the parent file, not in the fixture.
  const declarations = Bun.spawnSync(["git", "grep", "-l", "mod ", "--", "src-tauri/src"]);
  // A module's children live beside it only when it is a crate or directory
  // root; any other `foo.rs` owns a `foo/` of its own. Both layouts Rust
  // accepts for the child are recorded, since only one of them exists.
  const childrenOf = (parent: string, wantGated: boolean): string[] => {
    const stem = parent.slice(parent.lastIndexOf("/") + 1, -".rs".length);
    const base = ["lib", "main", "mod"].includes(stem)
      ? parent.slice(0, parent.lastIndexOf("/"))
      : parent.slice(0, -".rs".length);
    const code = withoutComments(readFileSync(parent, "utf8"), true, true);
    // The declaration's own attribute stack, read where it sits: a pattern
    // matching a bare `mod x;` at the start of a line would also match the one
    // a `#[cfg(test)]` on the line above gates, and call it shipped.
    return [...code.matchAll(/^\s*(?:pub(?:\((?:in\s+)?[\w:\s]+\))?\s+)?mod\s+(\w+)\s*;/gm)]
      .map((found) => {
        const at = found.index + found[0].search(/\S/);
        // The inline modules it sits in, outermost first: `mod tests { mod
        // fixtures; }` puts the file at `…/tests/fixtures.rs`, and reading the
        // declaration as a direct child would build the wrong path and scan a
        // test-only fixture as shipped code. Their gates are inherited too, an
        // item being test-only as soon as anything above it is.
        const enclosing: string[] = [];
        let gated = gatedToTests(attributeStack(code, at));
        for (const inline of code.matchAll(/((?:#\[[^\]]*\]\s*)*)mod\s+(\w+)\s*\{/g)) {
          const open = inline.index + inline[0].length - 1;
          if (at <= open || at >= closeOf(code, open, true)) continue;
          enclosing.push(inline[2]);
          gated ||= gatedToTests(inline[1]);
        }
        const directory = [base, ...enclosing].join("/");
        return { gated, paths: [`${directory}/${found[1]}.rs`, `${directory}/${found[1]}/mod.rs`] };
      })
      .filter((found) => found.gated === wantGated)
      .flatMap((found) => found.paths);
  };
  // Transitively: a gate on the root compiles the whole subtree under it for
  // tests alone, so the children of a gated module are gated too whether or
  // not they repeat the attribute, and their own children after them.
  const parents = new TextDecoder().decode(declarations.stdout).split("\n").filter(Boolean);
  // A file the crate also declares outside tests ships, whatever a second,
  // test-only declaration of the same module says: `#[cfg(test)] mod shared;`
  // beside `#[cfg(not(test))] mod shared;` compiles that file in production,
  // and skipping it would drop every kind it emits with nothing to say so.
  const shipped = new Set(parents.flatMap((parent) => childrenOf(parent, false)));
  const gated = new Set<string>();
  const pending = parents.flatMap((parent) => childrenOf(parent, true));
  while (pending.length > 0) {
    const module = pending.pop() as string;
    if (gated.has(module) || shipped.has(module)) continue;
    gated.add(module);
    if (!existsSync(module)) continue;
    pending.push(...childrenOf(module, true), ...childrenOf(module, false));
  }
  // `ErrorInfo`, not `fn error_info`: an implementation a macro writes leaves
  // no method in the source, so filtering on the method would never open the
  // file at all and every kind it emits would be missing from the comparison
  // with nothing to say so.
  // Both names: an implementation a macro writes leaves no method, and a child
  // reaching the trait through an alias its parent re-exports (`use
  // super::Info`) names it nowhere. Filtering on either one alone leaves the
  // file unopened and every kind it emits missing with nothing to say so.
  const grep = Bun.spawnSync([
    "git",
    "grep",
    "-l",
    "-e",
    "ErrorInfo",
    "-e",
    "error_info",
    "--",
    "src-tauri/src",
  ]);
  for (const file of new TextDecoder().decode(grep.stdout).split("\n").filter(Boolean)) {
    if (file === RUST_FILE) continue;
    if (gated.has(file)) continue;
    // `git grep -l` matches comments and strings too, and a file merely naming
    // `fn error_info` in prose would be reported as an unread source, failing
    // the suite over nothing. Only a definition in code counts.
    const code = withoutComments(readFileSync(file, "utf8"), true, true);
    // A body is what makes it a definition, exactly as above: a trait
    // declaring `fn error_info(&self);` emits no kind and must not count.
    // A derive or an attribute macro naming the trait writes the method during
    // expansion; nothing here can read what it produces, so it is reported
    // rather than passed over in silence.
    const generated = macroWrittenImplementations(code);
    if (generated.length > 0) {
      unread.push(`${file}: ${generated[0]}`);
      continue;
    }
    const defines = [...code.matchAll(/\bfn error_info\b/g)].some((found) => {
      // A fixture inside an inline `#[cfg(test)] mod tests { … }` ships no
      // more than one in a gated file: the gate is read at the definition, not
      // only at the file, exactly as it is inside `error.rs`.
      if (insideTestModule(found.index, code)) return false;
      const after = scanTopLevel(
        code,
        found.index,
        code.length,
        (at) => "{;".includes(code[at]),
        true,
      );
      if (code[after] !== "{") return false;
      // Inside an `impl … ErrorInfo for …`, the method IS the trait's, whatever
      // spelling the return type takes: a local alias for the triple is the
      // same type to rustc.
      // The trait is resolved through the file's own alias table, not matched
      // by name: a child module writing `use super::ErrorInfo as Info; impl
      // Info for NestedError` implements the very same trait, and reading the
      // header literally would leave every kind it emits out of coverage
      // while an arm missing from `translateAppError` still passed.
      // `impl` as a word, not as `"impl "`: `impl<\'a> Info for &\'a NestedError`
      // opens on `<` and would be missed by the spelling, leaving its kinds
      // out of coverage in silence.
      const enclosing = code.slice(0, found.index);
      const opened = [...enclosing.matchAll(/\bimpl\b/g)].pop();
      if (opened) {
        const header = /^impl\s*(?:<[^>]*>)?\s*([\p{ID_Continue}:]+)\s*(?:<[^>]*>)?\s+for\b/u.exec(
          enclosing.slice(opened.index),
        );
        if (header && resolveAlias(header[1].split("::").pop() as string, code) === "ErrorInfo") {
          return true;
        }
      }
      // The signature is what makes it this trait's method. An inherent
      // `error_info` returning something else belongs to another design and
      // emits no kind: reporting it would fail the suite over unrelated code.
      return /->\s*\(\s*&'static str,\s*&'static str,\s*(?:[\w:]*::)?ErrorArgs\s*\)/.test(
        code.slice(found.index, after),
      );
    });
    if (defines) unread.push(`${file}: defines \`error_info\` outside ${RUST_FILE}`);
  }
  return unread;
}

interface RustKind {
  kind: string;
  /** Message template, as the literal is written in the source. */
  template: string;
  /** `ErrorArgs` variant the arm builds. */
  argsVariant: string;
  origin: string;
}

/** Classifies each arm as a kind, as a delegation to another `error_info`, or
 *  as a shape this file does not know. `sources` names the impls the arms were
 *  read from, so a renamed impl shows up as coverage lost rather than as
 *  nothing at all. */
function rustKinds(): {
  kinds: RustKind[];
  unrecognized: string[];
  sources: string[];
  /** Owners of the `ErrorInfo` implementations, for reachability. */
  errorInfoOwners: string[];
  unread: string[];
  delegating: Set<string>;
} {
  const kinds: RustKind[] = [];
  const unrecognized: string[] = [];
  const delegating = new Set<string>();
  const { arms, spans } = rustArms();

  for (const arm of arms) {
    const origin = `${arm.owner}::${arm.variant}`;
    // `Self::Infra(e) => e.error_info()` and friends carry no kind of their
    // own: the kinds they forward to are collected from the impl they name.
    const delegation = /^([\p{ID_Continue}]+)\.error_info\(\)$/u.exec(arm.expression);
    if (delegation) {
      // The receiver has to be what the pattern binds. `Self::Infra(_payload)
      // => e.error_info()` reads as a delegation and would mark `InfraError`
      // reachable on the variant name alone, while the payload is never
      // consulted: its kinds would go on counting as emitted and removing
      // their stale frontend arms would fail instead.
      // The enum may be spelled out instead of `Self`, which matches the same
      // variant: `AppError::Infra(e)` and `Self::Infra(e)` bind alike.
      const bound =
        /^(?:Self|[\p{ID_Continue}:]+)::[\p{ID_Continue}]+\(\s*([\p{ID_Continue}]+)\s*\)$/u.exec(
          arm.pattern,
        );
      if (!bound || bound[1] !== delegation[1]) {
        unrecognized.push(
          `${origin}: delegates to \`${delegation[1]}\`, which its pattern does not bind`,
        );
        continue;
      }
      if (arm.owner === "AppError") delegating.add(arm.variant);
      continue;
    }

    // The tuple must BE the arm, closing parenthesis last. `(…).remap()` opens
    // like the expected shape, and reading only the tuple would validate one
    // the arm discards while an extension method returns another kind
    // altogether. Same reason the constructor below must fill its element.
    if (
      !arm.expression.startsWith("(") ||
      closeOf(arm.expression, 0, true) !== arm.expression.length - 1
    ) {
      unrecognized.push(
        `${origin}: expected a tuple or a delegation, got \`${arm.expression.slice(0, 60)}\``,
      );
      continue;
    }
    const parts = splitTopLevel(arm.expression, 0, true);
    if (parts.length !== 3) {
      unrecognized.push(`${origin}: expected (kind, template, args), got ${parts.length} elements`);
      continue;
    }
    const [kind, template, args] = parts;
    if (!STRING_LITERAL.test(kind) || !STRING_LITERAL.test(template)) {
      unrecognized.push(
        `${origin}: kind and template must be string literals, got \`${kind}\`, \`${template}\``,
      );
      continue;
    }
    // The constructor must BE the element, not merely open it:
    // `ErrorArgs::Name { name }.redact()` would record `Name` while an
    // inherent method returns something else entirely, and the template, the
    // frontend arm and the recorded variant would go on agreeing about fields
    // the backend never sends.
    // The constructor may be qualified, `crate::error::ErrorArgs::Detail`
    // building exactly the same value as the bare spelling.
    const argsVariant = /^(?:[\p{ID_Continue}:]*::)?ErrorArgs::([\p{ID_Continue}]+)\s*\{/u.exec(
      args.normalize("NFC"),
    );
    if (!argsVariant || closeOf(args, args.indexOf("{"), true) !== args.length - 1) {
      unrecognized.push(
        `${origin}: expected an ErrorArgs constructor filling the element, got \`${args.slice(0, 60)}\``,
      );
      continue;
    }
    const { malformed } = placeholdersOf(literalValue(template), true);
    if (malformed.length > 0) {
      unrecognized.push(
        `${origin}: template holds unreadable placeholders ${malformed.join(", ")}`,
      );
      continue;
    }
    kinds.push({
      kind: literalValue(kind),
      template: literalValue(template),
      argsVariant: argsVariant[1],
      origin,
    });
  }
  return {
    kinds,
    unrecognized,
    sources: [...new Set(arms.map((arm) => arm.owner))],
    errorInfoOwners: [
      ...new Set(
        spans
          .filter((span) => span.trait === "ErrorInfo" && !span.testOnly)
          .map((span) => span.owner),
      ),
    ],
    unread: [...unreadErrorInfo(spans), ...collidingPaths(spans)],
    delegating,
  };
}

/** Anomalies in the way `impl Serialize for AppError` writes the triple out.
 *
 *  Reading the match is not the whole story. What the frontend receives as
 *  `kind` is whatever `serialize_field("kind", …)` writes: a literal there, or
 *  the wrong binding, sends every error out under a name no arm can match while
 *  every other check here still agrees with itself. This is the last link of
 *  the chain, between the match this file reads and the JSON the UI parses. */
function serializationWiring(): string[] {
  // Every implementation, not the first one. `rustArms` already reads the arms
  // of all of them, and a second, cfg-gated serializer further down the file
  // could write a literal into `kind` on its platform while the first one
  // still shows the expected skeleton here.
  // Shipped implementations only. A `#[cfg(test)]` serializer may write a
  // snapshot string instead of the triple, which is valid where it lives and
  // reaches no frontend; holding it to the production shape would block it,
  // and reading it would describe a wire format nobody receives.
  const impls = implementationHeaders().filter(
    (impl) =>
      impl.trait === "Serialize" &&
      !gatedToTests(attributeStack(rustWithoutStrings, impl.index)) &&
      !insideTestModule(impl.index),
  );
  if (impls.length === 0) return ["no shipped `impl Serialize for AppError` to read"];
  return impls.flatMap((impl) => wiringOf(impl.open));
}

function wiringOf(at: number): string[] {
  const method = rustWithoutStrings.indexOf("fn serialize", at);
  const bodyOpen = scanTopLevel(
    rustSource,
    method,
    rustSource.length,
    (c) => rustSource[c] === "{",
    true,
  );
  const body = rustSource.slice(bodyOpen, closeOf(rustSource, bodyOpen, true) + 1);

  const bound = /let \((\w+), (\w+), (\w+)\) = match self\s*\{/.exec(body);
  if (!bound) return ["the match result is no longer bound as `let (kind, message, args)`"];

  const written = [...body.matchAll(/serialize_field\(\s*"(\w+)"\s*,\s*&?(\w+)\s*\)/g)].map(
    (field) => `${field[1]}=${field[2]}`,
  );
  const expected = [`kind=${bound[1]}`, `message=${bound[2]}`, `args=${bound[3]}`];
  if (written.join(" ") !== expected.join(" ")) {
    return [`fields written as [${written.join(", ")}], expected [${expected.join(", ")}]`];
  }

  // Those writes being right is not enough: they say nothing about what runs
  // around them. A branch before the match returning through another
  // serializer, or an early return after it, still leaves exactly one
  // `match self` and exactly these three fields, so everything above stays
  // green while some errors go out another way entirely. The body is pinned
  // whole, with the arms elided since they are read one by one elsewhere.
  const matchOpen = body.indexOf("{", body.indexOf("match self"));
  const skeleton = (
    body.slice(0, matchOpen) +
    "{…}" +
    body.slice(closeOf(body, matchOpen, true) + 1)
  )
    .replace(/\s+/g, " ")
    .trim();
  const shape =
    "{ let (kind, message, args) = match self {…}; " +
    'let mut state = serializer.serialize_struct("AppError", 3)?; ' +
    'state.serialize_field("kind", kind)?; ' +
    'state.serialize_field("message", message)?; ' +
    'state.serialize_field("args", &args)?; ' +
    "state.end() }";
  return skeleton === shape ? [] : [`serialize does more than write the triple: ${skeleton}`];
}

/** Import aliases declared in the file, `use … as Alias`, mapped to the name
 *  the aliased path ends with. A variant may hold `DomainServiceError` while its
 *  implementation is written for `ServiceError`: the serializer delegates to the
 *  same one, and comparing the two spellings would report a dead implementation
 *  and a missing one at once. */
const foreignImplementations: number[] = [];

/** The `impl ErrorInfo for …` and `impl Serialize for AppError` headers, read
 *  through the alias table rather than by their spelling. `use serde::Serialize
 *  as SerdeSerialize; impl SerdeSerialize for AppError` compiles the very same
 *  serializer, and a literal scan would collect none of its arms while
 *  reporting the implementation missing: an import tidied up would block the
 *  suite. Only the last path segment names a trait, here as for the owner. */
function implementationHeaders(): { trait: string; owner: string; index: number; open: number }[] {
  const headers: { trait: string; owner: string; index: number; open: number }[] = [];
  // Opening braces of `impl`s this file deliberately walks past, another
  // crate's `ErrorInfo` among them. Their methods are somebody else's and must
  // not be reported as an `error_info` no implementation covers.
  const foreign = foreignImplementations;
  foreign.length = 0;
  for (const found of rustWithoutStrings.matchAll(
    /\bimpl\s*(?:<[^<>]*(?:<[^<>]*>)?[^<>]*>)?\s*([\p{ID_Continue}:]+)\s*(?:<[^<>]*>)?\s+for\s+([\p{ID_Continue}:]+)\s*(?:<[^<>]*>)?\s*(?:where[\s\S]*?)?\{/gu,
  )) {
    const trait = resolveAlias(found[1].split("::").pop() as string);
    const owner = found[2];
    // `Serialize` is read for `AppError` alone: that implementation is what
    // reaches the frontend, and any other type's serializer says nothing here.
    if (trait === "Serialize") {
      // serde's, whichever way it is written: a third party's `Serialize`,
      // bare or qualified as `custom::Serialize`, would satisfy every arm and
      // wiring check here while serde sent the frontend another shape.
      const qualified = found[1].includes("::");
      if (
        qualified
          ? !/^(?:::)?serde::Serialize$/.test(found[1])
          : !serdeSerializeNames().has(found[1])
      ) {
        continue;
      }
      if (resolveAlias(owner.split("::").pop() as string) !== "AppError") continue;
    }
    // Qualified, `ErrorInfo` must be this module's own: `custom::ErrorInfo` is
    // another trait entirely, and reading its method as the error tuple would
    // block unrelated code or demand frontend arms for values the serializer
    // never emits. The `Serialize` branch above asks the same question.
    if (trait === "ErrorInfo" && found[1].includes("::")) {
      // This module's own trait, not any path ending in the name: a crate that
      // also defines `format::error::ErrorInfo` would see its implementations
      // harvested as AppError kinds.
      if (!/^(?:(?:crate|self|super)::)*(?:error::)?ErrorInfo$/.test(found[1])) {
        foreign.push(found.index + found[0].length - 1);
        continue;
      }
    }
    if (trait !== "ErrorInfo" && trait !== "Serialize") continue;
    headers.push({ trait, owner, index: found.index, open: found.index + found[0].length - 1 });
  }
  return headers;
}

/** The names this file binds to `serde::Serialize`.
 *
 *  Its own, from `use serde::Serialize`, and any it is renamed to, since
 *  `use serde::Serialize as SerdeSerialize` binds serde's trait just as well.
 *  What matters is the origin, not the spelling: a name bound to another
 *  crate's `Serialize` would shape the payload its own way while every check
 *  here still read the declaration. Both the derive and the hand-written
 *  `impl … for AppError` are trusted on this answer. */
function serdeSerializeNames(): Set<string> {
  const names = new Set<string>();
  for (const declaration of rustWithoutStrings.matchAll(
    /^(?:pub(?:\((?:in\s+)?[\w:\s]+\))?\s+)?use\s+serde::(\{[^}]*\}|[\w:]+(?:\s+as\s+\w+)?)\s*;/gm,
  )) {
    for (const entry of declaration[1].replace(/[{}]/g, "").split(",")) {
      const renamed = /^([\w:]+)\s+as\s+(\w+)$/.exec(entry.trim());
      if (renamed) {
        if (renamed[1].split("::").pop() === "Serialize") names.add(renamed[2]);
      } else if (entry.trim() === "Serialize") {
        names.add("Serialize");
      }
    }
  }
  return names;
}

/** An identifier as rustc holds it. Rust source is normalized to NFC at parse
 *  time, so a type written `ErreurÉtat` composed where it is implemented and
 *  decomposed where it is used is one type to the compiler; compared verbatim,
 *  the two spellings would read as an implementation both dead and missing. */
function canonical(name: string): string {
  return name.normalize("NFC");
}

function importAliases(source: string = rustWithoutStrings): Map<string, string[]> {
  // Several targets per name: mutually exclusive platform imports may reuse an
  // alias, `#[cfg(unix)] use UnixError as PlatformError` beside its Windows
  // twin. Each is the only one on its target, and keeping the last would call
  // the other platform's live implementation dead.
  const aliases = new Map<string, string[]>();
  const bind = (name: string, target: string) => {
    const already = aliases.get(canonical(name)) ?? [];
    if (!already.includes(canonical(target))) already.push(canonical(target));
    aliases.set(canonical(name), already);
  };
  // Grouped declarations count too: `use crate::domain::{a::A, b::B as Alias};`
  // aliases just as well as the ungrouped form.
  // Module scope only, the declaration starting the line: a `use … as …` inside
  // a function aliases in that block alone, and letting it into the table would
  // divert a name the enum and its implementations use at the top level.
  for (const declaration of source.matchAll(
    /^(?:pub(?:\((?:in\s+)?[\w:\s]+\))?\s+)?use\s[^;]*;/gm,
  )) {
    for (const found of declaration[0].matchAll(
      /([\p{ID_Continue}:]+)\s+as\s+([\p{ID_Continue}]+)/gu,
    )) {
      bind(found[2], found[1].split("::").pop() as string);
    }
  }
  // `type Alias = path::To::Type;` names the same type just as well.
  for (const found of source.matchAll(
    /^(?:pub(?:\((?:in\s+)?[\w:\s]+\))?\s+)?type\s+([\p{ID_Continue}]+)\s*=\s*([\p{ID_Continue}:]+)\s*;/gmu,
  )) {
    bind(found[1], found[2].split("::").pop() as string);
  }
  return aliases;
}

/** Follows an alias to the name it ultimately stands for. Aliases chain,
 *  `type Base = ServiceError; type Public = Base;` naming one type through
 *  three spellings, and a single lookup would stop halfway. The seen set guards
 *  against a cycle, which would not compile but must not hang this file. */
function resolveAlias(name: string, source: string = rustWithoutStrings): string {
  return resolveAliasAll(name, source)[0];
}

/** Every name an alias can ultimately stand for, aliases chaining. More than
 *  one only when `cfg` makes them exclusive, in which case each is real on its
 *  own target and all of them have to be reachable. */
function resolveAliasAll(name: string, source: string = rustWithoutStrings): string[] {
  const aliases = importAliases(source);
  const resolved: string[] = [];
  const seen = new Set<string>();
  const walk = (current: string) => {
    if (seen.has(current)) return;
    seen.add(current);
    const targets = aliases.get(current);
    if (!targets) {
      if (!resolved.includes(current)) resolved.push(current);
      return;
    }
    for (const target of targets) walk(target);
  };
  walk(canonical(name));
  return resolved.length > 0 ? resolved : [canonical(name)];
}

/** The `mod a::b` path enclosing `offset`, empty at module scope. Two child
 *  modules may each declare an unqualified `ServiceError`, and their written
 *  paths would otherwise be identical, which this file reads as one type under
 *  mutually exclusive `cfg` attributes. */
function modulePathAt(offset: number): string {
  const path: string[] = [];
  for (const found of rustWithoutStrings.matchAll(/\bmod\s+([\p{ID_Continue}]+)\s*\{/gu)) {
    const open = found.index + found[0].length - 1;
    if (offset > open && offset < closeOf(rustWithoutStrings, open, true)) path.push(found[1]);
  }
  return path.join("::");
}

/** Error types `AppError` can hold, one entry per variant. */
/** The type a payload ultimately holds, once the smart pointers that deref to
 *  it are peeled off. `Service(Box<ServiceError>)` reduces the size of the
 *  enum and changes nothing else: the arm still reaches `error_info` through
 *  the deref and emits the same kinds, so reading the container as the payload
 *  type would report the real one dead. Only pointers that deref to their
 *  content are peeled: `Vec<ServiceError>` is not one error, and an arm
 *  holding one cannot delegate to it. Returns null for anything else, which
 *  leaves the variant unread rather than read as the wrong type. */
function unwrapped(payload: string): string | null {
  let current = payload.trim();
  for (;;) {
    const generic = /^([\p{ID_Continue}:]+)\s*<([\s\S]+)>$/u.exec(current);
    if (!generic) return /^[\p{ID_Continue}:]+$/u.test(current) ? current : null;
    if (!["Box", "Rc", "Arc"].includes(generic[1].split("::").pop() as string)) return null;
    current = generic[2].trim();
  }
}

function appErrorVariants(): { variant: string; type: string }[] {
  // Any visibility: `pub(crate) enum AppError` declares the same variants.
  const declaration = /^(?:pub(?:\((?:in\s+)?[\w:\s]+\))?\s+)?enum AppError \{/m.exec(
    rustWithoutStrings,
  );
  if (!declaration) throw new Error("no `enum AppError` in error.rs");
  const at = declaration.index;
  // Read on the string-blanked view: a variant's `#[doc = "Use ] here"]` holds
  // a bracket that is text, and the attribute pattern below would end there and
  // reject the variant. Only names are needed here, never a literal.
  return splitTopLevel(rustWithoutStrings, rustWithoutStrings.indexOf("{", at), true).flatMap(
    (variant) => {
      // Only the newtype shape carries a payload. A variant without one cannot
      // delegate, its arm building the triple itself, and reachability needs
      // payload types for delegating arms alone.
      // Attributes may sit on the variant and on its payload alike; none of them
      // names the type, `#[from]` included.
      const parsed =
        /^(?:#\[[^\]]*\]\s*)*([\p{ID_Continue}]+)\((?:\s*#\[[^\]]*\])*\s*([\p{ID_Continue}:<>\s]+?)\s*\)$/u.exec(
          variant,
        );
      if (!parsed) return [];
      // A `cfg(test)` variant reaches no shipped build: its payload cannot be
      // demanded a production implementation, exactly as the arm scanner
      // leaves its arm out. Mutually exclusive declarations may reuse a name,
      // and reachability matches on the name alone.
      if (gatedToTests(/^(?:#\[[^\]]*\]\s*)*/.exec(variant.trim())?.[0] ?? "")) return [];
      const written = unwrapped(parsed[2]);
      if (written === null) return [];
      // One entry per reachable target: a payload named through a `cfg`-split
      // alias stands for a different type on each platform, and both of their
      // implementations are live.
      return resolveAliasAll(written.split("::").pop() as string).map((type) => ({
        variant: parsed[1],
        type,
      }));
    },
  );
}

/** `ErrorInfo` implementations no `AppError` variant reaches, and variants
 *  with no implementation.
 *
 *  Kinds are harvested from every `impl ErrorInfo` in the file, which assumes
 *  each one is reachable. Drop the `AppError::Service` variant and its
 *  serialization arm while leaving `impl ErrorInfo for ServiceError` behind,
 *  and its thirty kinds keep counting as emitted: a `translateAppError` arm for
 *  any of them then passes for live while the backend can no longer produce it.
 *
 *  Reachability is read one level deep, from the variants of `AppError` itself,
 *  which is where this file is self-sufficient. An implementation reached only
 *  through a nested delegation would be reported here rather than assumed
 *  reachable: resolving those would mean parsing domain enums this file never
 *  opens, and a check that says plainly what it does not know beats a guess. */
function unreachableImplementations(sources: string[], delegating: Set<string>): string[] {
  // Reachability follows the serializer's arms, not the enum's variants. A
  // variant can stay in `AppError` while its arm stops delegating and returns
  // a tuple of its own: the payload's implementation is then dead, yet holding
  // its type would keep counting its kinds as emitted, so stale frontend arms
  // would pass and removing them would fail CI instead.
  const held = new Set(
    appErrorVariants()
      .filter((entry) => delegating.has(entry.variant))
      .map((entry) => entry.type),
  );
  // The list already holds `ErrorInfo` owners only, so no name has to be
  // excluded here: `AppError` carrying its own `ErrorInfo` implementation is a
  // helper the serializer may never use, and it has to answer for reachability
  // like any other.
  const implemented = new Set(sources);
  return [
    ...[...implemented]
      .filter((type) => !held.has(type))
      .map((type) => `impl ErrorInfo for ${type}: no AppError arm delegates to it`),
    ...[...held]
      .filter((type) => !implemented.has(type))
      .map((type) => `AppError delegates to ${type}: no \`impl ErrorInfo\` read for it`),
  ].sort();
}

/** Container-level serde attributes on `ErrorArgs` that this file cannot
 *  account for.
 *
 *  The field names below are read from the declaration, with per-field
 *  `rename` applied. A container rule renames them too: `rename_all_fields`
 *  or a tagged representation would change what the frontend actually
 *  receives while the declaration still reads the same, and the checks on
 *  both sides would go on agreeing about names no longer serialized. Only
 *  the attribute in place today is accepted; anything else has to be looked
 *  at rather than assumed harmless. */
const ACCEPTED_SERDE_CONTAINER_ATTRIBUTES = ["untagged"];

/** Non-serde attributes on `ErrorArgs` known to rename nothing. */
const ACCEPTED_CONTAINER_ATTRIBUTES = ["derive", "doc"];

function errorArgsContainerRules(): string[] {
  // Module scope, the declaration opening its line: a fixture enum of the same
  // name declared in a nested module would otherwise be the one read, and its
  // fields checked in place of the real ones.
  const found = /^(?:pub(?:\((?:in\s+)?[\w:\s]+\))?\s+)?enum ErrorArgs \{/m.exec(
    rustWithoutStrings,
  );
  if (!found) throw new Error("no module-level `enum ErrorArgs` in error.rs");
  const declaration = found.index;
  // From the start of the declaration LINE: `enum` is preceded by
  // `pub(crate) `, and walking back from the keyword itself stops on that
  // closing parenthesis before reaching a single attribute.
  const at = rustSource.lastIndexOf("\n", declaration) + 1;

  // Attributes are read by walking back from the declaration and matching
  // brackets, never line by line: `#[serde(\n  untagged,\n  rename_all_fields
  // = "…"\n)]` puts a bare `)]` on the line above the declaration, and a
  // line-shaped reader stops there having reported nothing, which is exactly
  // the case this check exists for.
  const rules: string[] = [];
  let derived = false;
  let untagged = false;
  let i = at;
  for (;;) {
    // Comments are blanks by now, so this one loop steps over them too,
    // wherever they sit: whole lines, trailing halves, or blocks between two
    // attributes. Four separate defects lived here before that.
    while (i > 0 && /\s/.test(rustSource[i - 1])) i--;
    if (rustSource[i - 1] !== "]") break;
    // Brackets are matched on the string-blanked view: `#[doc = "Voir [name"]`
    // holds a bracket that is text, and counting it stops the walk short of
    // the attributes above. The attribute itself is sliced from `rustSource`
    // just below, literals intact.
    let depth = 0;
    let open = i - 1;
    for (; open >= 0; open--) {
      if (rustWithoutStrings[open] === "]") depth++;
      else if (rustWithoutStrings[open] === "[") {
        depth--;
        if (depth === 0) break;
      }
    }
    if (open < 1 || rustSource[open - 1] !== "#") break;
    const attribute = rustSource.slice(open + 1, i - 1);
    // Two shapes: `name(…)` and `name = value`, the latter being how `doc` and
    // friends are written. Both are named, and the name is what decides.
    const named = /^\s*(\w+)\s*[(=]/.exec(attribute);
    if (!named) {
      rules.push(
        `ErrorArgs carries \`#[${attribute.trim().slice(0, 40)}]\`, which this guard cannot read`,
      );
    } else if (named[1] === "serde" && attribute.includes("(")) {
      for (const rule of splitTopLevel(attribute, attribute.indexOf("("), true)) {
        if (rule === "untagged") untagged = true;
        if (!ACCEPTED_SERDE_CONTAINER_ATTRIBUTES.includes(rule)) {
          rules.push(
            `ErrorArgs carries \`#[serde(${rule})]\`, whose effect on field names is unread`,
          );
        }
      }
    } else if (!ACCEPTED_CONTAINER_ATTRIBUTES.includes(named[1])) {
      // `cfg_attr` is what makes this branch necessary: it wraps a serde rule
      // under a platform condition, so the outer name is not `serde` and the
      // rule inside would go unread while renaming every field on that
      // platform. Nothing unclassified is assumed harmless.
      rules.push(`ErrorArgs carries \`#[${named[1]}(…)]\`, whose effect on field names is unread`);
    }
    i = open - 1;
    if (named && named[1] === "derive") {
      // `serde::Serialize` derives just as well as `Serialize`, so the last
      // path segment is what counts; comparing the whole entry reported the
      // derive missing on a file that still had it. Bare, the name has to be
      // serde's, which `serdeBindsSerialize` decides.
      derived ||= splitTopLevel(attribute, attribute.indexOf("("), true).some((entry) => {
        const name = entry.trim();
        return name === "serde::Serialize" || serdeSerializeNames().has(name);
      });
    }
  }
  // Narrowing the Serialize scan to AppError left this open: replace the
  // derive with a hand-written `impl Serialize for ErrorArgs` and the fields
  // read from the declaration stop describing what is sent, while nothing here
  // would look at that impl. The derived serializer is what makes the
  // declaration authoritative, so it has to still be there, and alone.
  if (!derived) rules.push("ErrorArgs no longer derives its serializer");
  // Present, not merely tolerated: without it serde tags each variant by name
  // and nests its fields under it, so `args.detail` finds nothing while every
  // field and template check here still agrees.
  if (!untagged) rules.push("ErrorArgs is no longer `#[serde(untagged)]`");
  if (/impl (?:[\w:]*::)?Serialize for ErrorArgs\b/.test(rustWithoutStrings)) {
    rules.push("ErrorArgs has a hand-written Serialize this guard does not read");
  }
  return rules;
}

/** Field names each `ErrorArgs` variant serializes, serde renames applied.
 *  The renamed name is the one the frontend reads off `args`, so it is the
 *  only one worth comparing against a template placeholder. */
/** Whether a `cfg` condition can still hold once `test` is off, which is what
 *  decides that an item ships.
 *
 *  This asks whether the condition is SATISFIABLE with `test` false, not what
 *  it evaluates to under some fixed reading of the other predicates: assuming
 *  every one of them true and negating that answer calls `not(unix)` test-only,
 *  though it is exactly how a Windows-only item is written. So each predicate
 *  other than `test` is left free and the assignments are enumerated. Two of
 *  them may be mutually exclusive in reality, `target_os` twice over, which
 *  only ever makes this answer "ships" too readily: it never hides an item
 *  that does ship, which is the direction that would drop kinds from the
 *  comparison. */
function holdsOutsideTests(condition: string): boolean {
  const free = [...new Set(cfgPredicates(condition))].filter((name) => name !== "test");
  // A guard, not a limit reached in practice: a condition naming this many
  // distinct predicates is read as shipping rather than enumerated.
  if (free.length > 16) return true;
  for (let assignment = 0; assignment < 1 << free.length; assignment++) {
    const truth = new Map<string, boolean>([["test", false]]);
    free.forEach((name, bit) => truth.set(name, (assignment & (1 << bit)) !== 0));
    if (evaluateCfg(condition, truth)) return true;
  }
  return false;
}

/** The leaves of a `cfg` condition: everything that is not `all`, `any` or
 *  `not`. `target_os = "macos"` is one predicate, not a name and a string. */
function cfgPredicates(condition: string): string[] {
  const text = condition.trim();
  const call = /^(all|any|not)\s*\(([\s\S]*)\)$/.exec(text);
  if (!call) return text === "" ? [] : [text];
  return splitTopLevel(`(${call[2]})`, 0, true).flatMap((part) => cfgPredicates(part));
}

function evaluateCfg(condition: string, truth: Map<string, boolean>): boolean {
  const text = condition.trim();
  const call = /^(all|any|not)\s*\(([\s\S]*)\)$/.exec(text);
  if (!call) return truth.get(text) ?? true;
  const parts = splitTopLevel(`(${call[2]})`, 0, true);
  if (call[1] === "not") return !evaluateCfg(parts[0] ?? "", truth);
  // Rust reads an empty `all()` as true and an empty `any()` as false, which
  // is what `every` and `some` give on an empty list.
  return call[1] === "all"
    ? parts.every((part) => evaluateCfg(part, truth))
    : parts.some((part) => evaluateCfg(part, truth));
}

/** Whether an attribute stack gates its item to test builds. Reads every `cfg`
 *  it carries, rather than the one spelling `#[cfg(test)]`: `#[cfg(all(test,
 *  unix))]` gates just as surely, and taken for production its kinds would be
 *  demanded of `translateAppError`. */
function gatedToTests(attributes: string): boolean {
  const conditions = [...attributes.matchAll(/#\[cfg\(([\s\S]*?)\)\]/g)].map((found) => found[1]);
  // `#[cfg_attr(C, cfg(D))]` applies `cfg(D)` when C holds and nothing when it
  // does not, so the item exists exactly when `any(not(C), D)` does. A
  // `cfg_attr` carrying anything else, a derive say, does not decide existence
  // and is left alone.
  for (const found of attributes.matchAll(/#\[cfg_attr\s*\(([\s\S]*?)\)\]/g)) {
    // Every attribute it carries, not just a lone second one: `cfg_attr` takes
    // any number, and Rust applies each of them when the condition holds.
    const parts = splitTopLevel(`(${found[1]})`, 0, true);
    for (const attribute of parts.slice(1)) {
      const applied = /^cfg\s*\(([\s\S]*)\)$/.exec(attribute.trim());
      if (applied) conditions.push(`any(not(${parts[0].trim()}), ${applied[1]})`);
    }
  }
  if (conditions.length === 0) return false;
  // Stacked gates are one conjunction, and must be decided under a single
  // assignment: `#[cfg(any(test, unix))] #[cfg(any(test, not(unix)))]` holds
  // in tests and nowhere else, though each line taken alone ships.
  return !holdsOutsideTests(`all(${conditions.join(", ")})`);
}

function errorArgsVariants(): Map<string, string[][]> {
  const found = /^(?:pub(?:\((?:in\s+)?[\w:\s]+\))?\s+)?enum ErrorArgs \{/m.exec(
    rustWithoutStrings,
  );
  if (!found) throw new Error("no module-level `enum ErrorArgs` in error.rs");
  const at = found.index;
  const open = rustWithoutStrings.indexOf("{", at);

  const variants = new Map<string, string[][]>();
  for (const variant of splitTopLevel(rustSource, open, true)) {
    // A variant may carry attributes too. Documentation changes nothing to the
    // untagged serialization; any other rule is refused, as on the fields.
    let head = variant.trim();
    let headBlanked = withoutComments(head, true, true);
    let testGated = false;
    for (;;) {
      const bounds = /^#\[([\s\S]*?)\]\s*/.exec(headBlanked);
      if (!bounds) break;
      const inside = head.slice(2, bounds[1].length + 2).trim();
      // `doc = "…"` and `doc(alias = "…")` both document and neither renames.
      // A platform `cfg` neither renames nor reshapes: the variant ships on its
      // target, exactly as the arm scanner keeps platform-gated arms. A
      // `cfg(test)` variant ships nowhere, and is dropped below.
      const condition = /^cfg\s*\(([\s\S]*)\)$/.exec(inside);
      const shipsOutsideTests = condition ? holdsOutsideTests(condition[1]) : false;
      if (condition && !shipsOutsideTests) {
        testGated = true;
      } else if (!condition && !/^doc\s*[=(]/.test(inside)) {
        throw new Error(`unsupported ErrorArgs variant attribute: #[${inside.slice(0, 40)}]`);
      }
      head = head.slice(bounds[0].length);
      headBlanked = headBlanked.slice(bounds[0].length);
    }
    // Normalized like the fields: rustc canonicalizes both the declaration and
    // the constructor that names it, so the two must be compared in one form.
    const named = /^([\p{ID_Continue}]+)\s*\{/u.exec(head.normalize("NFC"));
    if (!named) throw new Error(`unsupported ErrorArgs variant: ${variant.slice(0, 60)}`);
    const fields = splitTopLevel(head, head.indexOf("{"), true).map((field) => {
      // A field may carry several attributes. `serde(rename = "…")` is the one
      // that decides the serialized name; `doc` and the like change nothing and
      // must not make the field unreadable, a documentation-only change having
      // no business failing this suite. Any other serde rule is refused, since
      // it could rename or drop the field.
      let rest = field.trim();
      // Attribute boundaries are found on a blanked copy of the same length, a
      // `#[doc = "Identifier ] shown"]` holding a bracket that is text; the
      // attribute itself is sliced from the field, literals intact, since
      // `serde(rename = "…")` carries its name in one.
      let blanked = withoutComments(rest, true, true);
      let renamed: string | undefined;
      for (;;) {
        const bounds = /^#\[([\s\S]*?)\]\s*/.exec(blanked);
        if (!bounds) break;
        const attribute = [rest.slice(0, bounds[0].length), rest.slice(2, bounds[1].length + 2)];
        blanked = blanked.slice(bounds[0].length);
        // Not normalized: serde emits this string verbatim, so the key the
        // frontend reads is exactly what is written here. Only declared
        // identifiers, which rustc canonicalizes, are normalized.
        const rename = /^serde\(rename = "([\p{ID_Continue}]+)"\)$/u.exec(attribute[1].trim());
        if (rename) renamed = rename[1];
        else if (!/^doc\s*[=(]/.test(attribute[1].trim())) {
          throw new Error(`unsupported ErrorArgs field attribute: ${attribute[0].trim()}`);
        }
        rest = rest.slice(attribute[0].length);
      }
      // `r#type` is how a field takes a keyword for a name; the serialized name
      // is the one without the prefix, and a `serde(rename)` overrides it.
      // Normalized: rustc canonicalizes identifiers to NFC, so that is the key
      // serde emits. Keeping the source spelling would let a decomposed field
      // agree with a decomposed template and a decomposed property while the
      // JSON carries the composed name and interpolation comes out empty.
      const named = /^(?:r#)?([\p{ID_Continue}]+)\s*:\s*([\s\S]+)$/u.exec(rest.normalize("NFC"));
      if (!named) throw new Error(`unsupported ErrorArgs field: ${field.slice(0, 60)}`);
      const serialized = renamed ?? named[1];
      // `count` is what i18next picks a plural form on, and it picks on a
      // number. Declared `String` here it serializes as a string, the mapper's
      // `Number` turns it into `NaN`, and the form served has nothing to do
      // with the value the backend meant.
      if (
        serialized === "count" &&
        !/^(?:u|i)(?:8|16|32|64|128|size)$|^f(?:32|64)$/.test(named[2].trim())
      ) {
        reservedFieldTypes.push(
          `ErrorArgs \`count\` is declared \`${named[2].trim()}\`, which is not numeric`,
        );
      }
      return serialized;
    });
    // A `cfg(test)` variant is compiled for no shipped target: keeping it here
    // would let a fixture stand in for the real payload of a mapped kind.
    // Every declaration of the name is kept, not the last one: mutually
    // exclusive gates may declare `Detail` with different fields, each valid
    // on its target, and overwriting by name would check the arms against one
    // platform while the other serializes nothing for `args.detail`.
    if (!testGated) variants.set(named[1], [...(variants.get(named[1]) ?? []), fields]);
  }
  return variants;
}

/** True when `text` holds nothing but whitespace. Comments are already blank
 *  by the time anything gets here, so a clause always ends in some. */
function isTrailingNoise(text: string): boolean {
  return text.trim() === "";
}

interface TsCase {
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
function tsCases(): { cases: TsCase[]; unrecognized: string[]; fallsBackToNull: boolean } {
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

const LOCALES_DIR = "src/i18n/locales";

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
function localizedMessages(cases: TsCase[]): string[] {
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

const rust = rustKinds();
const ts = tsCases();
const argsVariants = errorArgsVariants();

const I18N_ENTRY = "src/i18n/index.ts";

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
/** The same text with its comments blanked, for the application's own sources.
 *
 *  `withoutComments` is not used here: it reads regular expressions, and these
 *  files hold JSX, whose `/` is not a delimiter it knows. This one skips
 *  strings and templates so a `//` inside one is left alone, and blanks the
 *  comments; it never looks at a `/` that is not followed by `/` or `*`, so
 *  JSX and division pass through untouched. Lengths are preserved. */
function withoutJsComments(source: string, blankStrings = false): string {
  let out = "";
  for (let at = 0; at < source.length;) {
    const char = source[at];
    if (char === '"' || char === "'" || char === "`") {
      let end = at + 1;
      while (end < source.length && source[end] !== char) end += source[end] === "\\" ? 2 : 1;
      const literal = source.slice(at, Math.min(end + 1, source.length));
      out += blankStrings ? literal.replace(/[^\n]/g, " ") : literal;
      at = end + 1;
      continue;
    }
    if (char === "/" && source[at + 1] === "/") {
      const end = source.indexOf("\n", at);
      const stop = end === -1 ? source.length : end;
      out += " ".repeat(stop - at);
      at = stop;
      continue;
    }
    if (char === "/" && source[at + 1] === "*") {
      const end = source.indexOf("*/", at + 2);
      const stop = end === -1 ? source.length : end + 2;
      out += source.slice(at, stop).replace(/[^\n]/g, " ");
      at = stop;
      continue;
    }
    out += char;
    at += 1;
  }
  return out;
}

const HTML_ENTRY = "index.html";

/** The module Vite executes, read from the page it serves rather than assumed:
 *  renaming the entry while leaving the old file in the tree would keep the
 *  walk below starting from a module nothing runs. */
function entryFile(): string | null {
  // The module script that loads one of the application's own sources: the page
  // also carries plain scripts, a theme bootstrap among them, which import
  // nothing and would stop the walk before it starts.
  // Comments stripped first, and the attributes read in any order: a commented
  // script left in the page would otherwise answer for the live one, whose own
  // attributes need not be spelled in the order this looks for.
  const page = readFileSync(HTML_ENTRY, "utf8").replace(/<!--[\s\S]*?-->/g, "");
  const found = [...page.matchAll(/<script\b([^>]*)>/g)]
    .filter((tag) => /\btype\s*=\s*"module"/.test(tag[1]))
    .map((tag) => /\bsrc\s*=\s*"\/(src\/[^"]+\.[jt]sx?)"/.exec(tag[1]))
    .filter((source) => source !== null);
  return found.length === 1 ? found[0][1] : null;
}

/** Whether `target` is reached from the application's entry point through
 *  imports that survive compilation.
 *
 *  Read raw: these are the application's own files, `.tsx` among them, and the
 *  lexer knows nothing of JSX. Each pattern is anchored to a complete import
 *  statement at the start of a line, which no expression can produce, so what
 *  it finds is a declaration. An import whose every specifier is `type` is
 *  erased and does not count, whichever of the two spellings it uses. */
function reachesFromEntry(target: string): boolean {
  const entry = entryFile();
  if (entry === null) return false;
  const seen = new Set<string>();
  const pending = [entry];
  while (pending.length > 0) {
    const file = pending.pop() as string;
    if (seen.has(file)) continue;
    seen.add(file);
    if (file === target) return true;
    if (!existsSync(file)) continue;
    // Two views of the same text, as elsewhere in this file: declarations are
    // found on the one with comments and literals blanked, so a template
    // holding a line that reads like an import is not followed as an edge, and
    // the path is read from the one that still holds it, blanking erasing the
    // very thing an import is identified by.
    const raw = readFileSync(file, "utf8");
    const readable = withoutJsComments(raw);
    const structure = withoutJsComments(raw, true);
    for (const found of structure.matchAll(/^import\s+([^;\n]*);$/gm)) {
      const clause = found[1].trim();
      if (/^type\b/.test(clause)) continue;
      const specifiers = /^\{([^}]*)\}\s*from$/.exec(clause);
      if (
        specifiers &&
        !specifiers[1]
          .split(",")
          .filter((entry) => entry.trim() !== "")
          .some((entry) => !/^type\s/.test(entry.trim()))
      ) {
        continue;
      }
      const path = /"([^"\n]+)"\s*;$/.exec(
        readable.slice(found.index, found.index + found[0].length),
      );
      if (path) pending.push(...resolvedModule(file, path[1]));
    }
  }
  return false;
}

/** The files a specifier may denote, from an alias or a relative path. Package
 *  imports resolve to nothing here: the walk only follows the application's own
 *  sources, which is where the initializer lives. */
function resolvedModule(from: string, specifier: string): string[] {
  const base = specifier.startsWith("@/")
    ? `src/${specifier.slice(2)}`
    : specifier.startsWith(".")
      ? `${from.slice(0, from.lastIndexOf("/"))}/${specifier}`.replace(/\/\.\//g, "/")
      : null;
  if (base === null) return [];
  // `a/b/../c` is `a/c`, which the walk has to spell the same way `git` does.
  const normalised = base
    .split("/")
    .reduce<string[]>((parts, part) => {
      if (part === "..") parts.pop();
      else if (part !== ".") parts.push(part);
      return parts;
    }, [])
    .join("/");
  return [".ts", ".tsx", "/index.ts", "/index.tsx"].map((suffix) => `${normalised}${suffix}`);
}

function i18nextWiring(): string[] {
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
