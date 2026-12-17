import { skipOpaque } from "./tokens";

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
export function withoutComments(
  source: string,
  blankStrings = false,
  nestedBlocks = false,
): string {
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

/** Offset of a declaration at module scope.
 *
 *  The same text nested in a block or another function is a different binding,
 *  and the one that matters is the module-level mapper `getErrorMessage`
 *  actually calls: a complete copy inside `if (false)`, placed earlier in the
 *  file, was the one read while the live mapper could be missing an arm.
 *  Anchored to the start of a line, where this file's top-level declarations
 *  sit; the Rust side needs no equivalent, its implementations being collected
 *  by `matchAll` rather than resolved to a first hit. */
export function moduleIndexOf(source: string, declaration: string): number {
  if (source.startsWith(declaration)) return 0;
  const at = source.indexOf(`\n${declaration}`);
  return at === -1 ? -1 : at + 1;
}

/** Offset of the delimiter closing the one at `open`. */
export function closeOf(src: string, open: number, rust = false): number {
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
export function scanTopLevel(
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
export function splitTopLevel(src: string, open: number, rust = false): string[] {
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

/** True when `text` holds nothing but whitespace. Comments are already blank
 *  by the time anything gets here, so a clause always ends in some. */
export function isTrailingNoise(text: string): boolean {
  return text.trim() === "";
}
