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

/** Index just past the token starting at `i`, when that token is one whose
 *  contents must not be scanned for delimiters: a string literal, a line
 *  comment or a block comment. Returns -1 when `i` starts none of them.
 *
 *  Rust char literals are deliberately not handled: `'` also opens a lifetime
 *  (`&'static str`), and telling the two apart is not worth it while no arm
 *  contains a char literal. One introduced later cannot slip through silently,
 *  it would break the shape checks below. */
export function skipOpaque(src: string, i: number, nestedBlocks = false, cleaned?: string): number {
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
