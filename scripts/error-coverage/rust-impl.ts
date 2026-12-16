import { closeOf } from "./scan";
import { rustWithoutStrings } from "./sources";

export const foreignImplementations: number[] = [];

/** The `impl ErrorInfo for …` and `impl Serialize for AppError` headers, read
 *  through the alias table rather than by their spelling. `use serde::Serialize
 *  as SerdeSerialize; impl SerdeSerialize for AppError` compiles the very same
 *  serializer, and a literal scan would collect none of its arms while
 *  reporting the implementation missing: an import tidied up would block the
 *  suite. Only the last path segment names a trait, here as for the owner. */
export function implementationHeaders(): {
  trait: string;
  owner: string;
  index: number;
  open: number;
}[] {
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
export function serdeSerializeNames(): Set<string> {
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

/** Import aliases declared in the file, `use … as Alias`, mapped to the name
 *  the aliased path ends with. A variant may hold `DomainServiceError` while its
 *  implementation is written for `ServiceError`: the serializer delegates to the
 *  same one, and comparing the two spellings would report a dead implementation
 *  and a missing one at once. */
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
export function resolveAlias(name: string, source: string = rustWithoutStrings): string {
  return resolveAliasAll(name, source)[0];
}

/** Every name an alias can ultimately stand for, aliases chaining. More than
 *  one only when `cfg` makes them exclusive, in which case each is real on its
 *  own target and all of them have to be reachable. */
export function resolveAliasAll(name: string, source: string = rustWithoutStrings): string[] {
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
export function modulePathAt(offset: number): string {
  const path: string[] = [];
  for (const found of rustWithoutStrings.matchAll(/\bmod\s+([\p{ID_Continue}]+)\s*\{/gu)) {
    const open = found.index + found[0].length - 1;
    if (offset > open && offset < closeOf(rustWithoutStrings, open, true)) path.push(found[1]);
  }
  return path.join("::");
}
