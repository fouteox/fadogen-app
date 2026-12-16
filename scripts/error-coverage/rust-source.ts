import { closeOf, withoutComments } from "./scan";

/** A file module inherits the directories of enclosing inline modules. */
export function enclosingModules(code: string, at: number) {
  const result: { name: string; index: number }[] = [];
  for (const declaration of code.matchAll(/\bmod\s+([\p{ID_Continue}]+)\s*\{/gu)) {
    const open = declaration.index + declaration[0].length - 1;
    if (at > open && at < closeOf(code, open, true)) {
      result.push({ name: declaration[1], index: declaration.index });
    }
  }
  return result;
}

export function modulePaths(parent: string, code: string, index: number, name: string) {
  const directory = parent.replace(/\/(?:lib|main|mod)\.rs$/, "").replace(/\.rs$/, "");
  const base = [directory, ...enclosingModules(code, index).map((m) => m.name), name].join("/");
  return [base + ".rs", base + "/mod.rs"];
}

/** Expand file modules in place so the enclosing module and its cfg attributes
 * are visible to the same checks as inline implementations. */
export function readErrorModule(root: string, read: (path: string) => string | undefined) {
  const files = new Set<string>();
  function expand(file: string, source: string): string {
    files.add(file);
    const code = withoutComments(source, true, true);
    const declarations = /\bmod\s+(\w+)\s*;/g;
    let result = "",
      cursor = 0;
    for (const declaration of code.matchAll(declarations)) {
      const name = declaration[1];
      const matches = modulePaths(file, code, declaration.index, name).flatMap((path) => {
        const text = read(path);
        return text === undefined ? [] : [{ path, text }];
      });
      if (matches.length !== 1) throw new Error(`Expected one Rust module for ${name} in ${file}`);
      const [{ path, text }] = matches;
      const body = expand(path, text);
      result += source.slice(cursor, declaration.index) + "mod " + name + " {\n" + body + "\n}";
      cursor = declaration.index + declaration[0].length;
    }
    return result + source.slice(cursor);
  }
  const source = read(root);
  if (source === undefined) throw new Error("Missing " + root);
  return { source: expand(root, source), files };
}
