import { existsSync, readFileSync } from "node:fs";

import { posix } from "node:path";

export const HTML_ENTRY = "index.html";

/** Use the live module script from the Vite page. Multiple entries make the
 *  starting point ambiguous, so the guard must fail in that case. */
export function entryFile(html = readFileSync(HTML_ENTRY, "utf8")): string | null {
  const sources: string[] = [];
  new HTMLRewriter()
    .on("script[src]", {
      element(tag) {
        if (tag.getAttribute("type")?.trim().toLowerCase() !== "module") return;
        const src = tag.getAttribute("src");
        if (src && /^\/src\/.+\.[jt]sx?$/.test(src)) sources.push(src.slice(1));
      },
    })
    .transform(html);
  return sources.length === 1 ? sources[0] : null;
}

const scanners = {
  ts: new Bun.Transpiler({ loader: "ts" }),
  tsx: new Bun.Transpiler({ loader: "tsx" }),
};

export function runtimeImports(source: string, loader: keyof typeof scanners): string[] {
  return scanners[loader]
    .scanImports(source)
    .filter(({ kind }) => kind === "import-statement")
    .map(({ path }) => path);
}

/** Follow static imports from the application entry, skipping erased types. */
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
    const imports = runtimeImports(
      readFileSync(file, "utf8"),
      file.endsWith(".tsx") ? "tsx" : "ts",
    );
    for (const specifier of imports) {
      const resolved = resolvedModule(file, specifier);
      if (resolved) pending.push(resolved);
    }
  }
  return false;
}

/** Follow the first local match in Vite resolution order. */
function resolvedModule(from: string, specifier: string): string | undefined {
  const base = specifier.startsWith("@/")
    ? posix.join("src", specifier.slice(2))
    : specifier.startsWith(".")
      ? posix.join(posix.dirname(from), specifier)
      : null;
  if (!base?.startsWith("src/")) return;
  if (/\.tsx?$/.test(base)) return base;
  return [".ts", ".tsx", "/index.ts", "/index.tsx"].map((suffix) => base + suffix).find(existsSync);
}
