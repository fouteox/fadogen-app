import { withoutComments } from "./scan";

/** Expand file modules in place so the enclosing module and its cfg attributes
 * are visible to the same checks as inline implementations. */
export function readErrorModule(root: string, read: (path: string) => string | undefined) {
  const files = new Set<string>();
  function expand(file: string, source: string): string {
    files.add(file);
    const code = withoutComments(source, true, true);
    const directory = file.replace(/(?:\/mod)?\.rs$/, "");
    const declarations = /\bmod\s+(\w+)\s*;/g;
    let result = "",
      cursor = 0;
    for (const declaration of code.matchAll(declarations)) {
      const name = declaration[1];
      const base = directory + "/" + name;
      const child = read(base + ".rs");
      const index = read(base + "/mod.rs");
      if ((child === undefined) === (index === undefined)) {
        throw new Error("Expected one Rust module at " + base);
      }
      const body =
        child !== undefined ? expand(base + ".rs", child) : expand(base + "/mod.rs", index!);
      result += source.slice(cursor, declaration.index) + "mod " + name + " {\n" + body + "\n}";
      cursor = declaration.index + declaration[0].length;
    }
    return result + source.slice(cursor);
  }
  const source = read(root);
  if (source === undefined) throw new Error("Missing " + root);
  return { source: expand(root, source), files };
}
