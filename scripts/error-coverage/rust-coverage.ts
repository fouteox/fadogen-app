import { existsSync, readFileSync } from "node:fs";
import { type ImplSpan } from "./rust-arms";
import { attributeStack, gatedToTests, insideTestModule } from "./rust-cfg";
import { foreignImplementations, resolveAlias } from "./rust-impl";
import { closeOf, scanTopLevel, withoutComments } from "./scan";
import { RUST_FILE, rustFiles, rustSource, rustWithoutStrings } from "./sources";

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
export function unreadErrorInfo(spans: ImplSpan[]): string[] {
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
    if (rustFiles.has(file)) continue;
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
