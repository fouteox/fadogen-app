import { existsSync, readFileSync } from "node:fs";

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

export const HTML_ENTRY = "index.html";

/** The module Vite executes, read from the page it serves rather than assumed:
 *  renaming the entry while leaving the old file in the tree would keep the
 *  walk below starting from a module nothing runs. */
export function entryFile(): string | null {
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
export function reachesFromEntry(target: string): boolean {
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
