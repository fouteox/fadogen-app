import { closeOf, splitTopLevel } from "./scan";
import { rustWithoutStrings } from "./sources";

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
export function attributeStack(source: string, at: number): string {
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

/** Whether `offset` sits inside a `#[cfg(test)] mod …` block. A fixture is
 *  often placed in the test module rather than carrying the attribute itself,
 *  and it ships no further for it. */
export function insideTestModule(offset: number, source: string = rustWithoutStrings): boolean {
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
export function holdsOutsideTests(condition: string): boolean {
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
export function gatedToTests(attributes: string): boolean {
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
