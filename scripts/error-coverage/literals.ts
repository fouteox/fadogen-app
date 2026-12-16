/** A complete double-quoted literal, the form Rust and TypeScript share.
 *
 *  `.` excludes newlines here on purpose, so a literal broken across lines by a
 *  trailing backslash is refused rather than read. The two languages decode
 *  that continuation differently, Rust dropping the newline AND the indentation
 *  that follows where JavaScript drops only the newline, so identical spellings
 *  would carry different text at runtime while the comparisons below, which
 *  work on the literals as written, saw them as equal. Escapes that stay on one
 *  line are refused too, by `placeholdersOf`. */
export const STRING_LITERAL = /^(?:"(?:[^"\\]|\\.)*"|r(#*)"[\s\S]*"\1)$/;

/** The text a literal denotes. A raw Rust literal holds it as written, an
 *  ordinary one needs its escapes decoded, and both sides are compared on this
 *  value rather than on their spelling: `r"Database error: {{detail}}"` and
 *  `"Database error: {{detail}}"` serialize exactly the same string. */
export const unreadableLiterals: string[] = [];

export function literalValue(literal: string): string {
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
export function placeholdersOf(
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
