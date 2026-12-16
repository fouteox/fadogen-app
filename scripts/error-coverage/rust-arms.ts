import { attributeStack, gatedToTests, insideTestModule } from "./rust-cfg";
import { implementationHeaders, modulePathAt, resolveAliasAll } from "./rust-impl";
import { closeOf, isTrailingNoise, scanTopLevel, withoutComments } from "./scan";
import { rustSource, rustWithoutStrings } from "./sources";

/** Source range of an impl this guard read, used to tell an `error_info` it
 *  covers from one it never saw. */
export interface ImplSpan {
  owner: string;
  /** The trait implemented, `ErrorInfo` or `Serialize`. */
  trait: string;
  /** Behind `#[cfg(test)]`: read so its method counts as covered, but its arms
   *  emit nothing a user can see and stay out of every comparison. */
  testOnly: boolean;
  /** The path as written, to tell homonyms from two modules apart. */
  path: string;
  start: number;
  end: number;
}

interface RustArm {
  /** The enum the `impl ErrorInfo` block is written for. */
  owner: string;
  /** Variant name, for failure messages only. */
  variant: string;
  /** The arm's pattern, whose binding a delegation must call. */
  pattern: string;
  expression: string;
}

/** Every arm of every `match self` that can produce a kind: the `impl
 *  ErrorInfo` blocks, and `impl Serialize for AppError`.
 *
 *  The Serialize match is the real entry point, the one that turns an AppError
 *  into the `(kind, message, args)` triple the frontend receives. Each of its
 *  arms delegates to an `error_info` today, but one building a tuple inline
 *  would emit a kind no `impl ErrorInfo` carries: reading only the ErrorInfo
 *  blocks would leave that kind out of the comparison, and this guard would
 *  pass on the very thing it looks for. The Serialize arms go through the same
 *  classifier as the rest.
 *
 *  Arms are cut by scanning the match body end to end rather than by matching
 *  each one: an arm written in an unforeseen shape then surfaces as an arm
 *  this file cannot classify, instead of being swallowed by its neighbour and
 *  disappearing from the comparison. */
export function rustArms(): { arms: RustArm[]; spans: ImplSpan[] } {
  const arms: RustArm[] = [];
  const spans: ImplSpan[] = [];
  // `Serialize` is narrowed to AppError: every check here understands that one
  // serializer and no other. A manual `Serialize` for some helper in this
  // module is a legitimate thing to write, and matching it would demand a
  // single `match self` in its method, read its arms as error triples, or
  // report its type as unreachable, turning this guard red over code that maps
  // nothing. `ErrorInfo` stays open, every implementation of it counting.
  // The trait may be written qualified, `impl serde::Serialize for AppError`
  // or `impl crate::error::ErrorInfo for TeamError`, which serializes and
  // implements exactly the same. Only the last path segment identifies it.
  // Owner and payload paths may be qualified on both sides: `impl ErrorInfo for
  // crate::infra::error::InfraError` implements exactly the same trait for
  // exactly the same type. Only the last segment names it.
  for (const impl of implementationHeaders()) {
    // A `#[cfg(test)]` implementation ships with no build: its kinds never reach
    // a user, and demanding a frontend arm for them, or reporting it
    // unreachable, would fail the suite over a fixture. Platform conditions are
    // kept, those do ship.
    // The whole stack, not the last one and not a fixed window before the item:
    // `#[cfg(test)] #[allow(dead_code)] impl` gates just as surely, and so does
    // a `cfg` sitting behind a long doc comment, which Rust still applies.
    const testOnly =
      gatedToTests(attributeStack(rustWithoutStrings, impl.index)) || insideTestModule(impl.index);
    // A test-only serializer is not read at all. It may write a snapshot string
    // rather than the triple, which is valid where it lives and reaches no
    // frontend, and holding it to the production shape below would throw on a
    // serializer that cannot ship. Its arms carry no kind a user can see, the
    // shipped serializer beside it carrying those.
    if (testOnly && impl.trait === "Serialize") continue;
    const path = impl.owner;
    const written = path.split("::").pop() as string;
    // Aliases are resolved on this side as well as on the payload side, or a
    // type aliased in both places would look dead here and missing there.
    // Every target, as on the payload side: an implementation written against
    // a `cfg`-split alias covers each type the alias names, one per platform,
    // and collapsing it to the first would report the others without one.
    const owners = resolveAliasAll(written);
    // The first names the implementation in messages and in its arms; every
    // one of them is recorded as implemented, since the single `impl` covers
    // each type the alias names.
    const owner = owners[0];
    const trait = impl.trait;
    const implOpen = impl.open;
    const implEnd = closeOf(rustSource, implOpen, true);
    const scope = modulePathAt(impl.index);
    for (const implemented of owners) {
      spans.push({
        owner: implemented,
        trait,
        testOnly,
        path: scope ? `${scope}::${path}` : path,
        start: implOpen,
        end: implEnd,
      });
    }
    const body = rustSource.slice(implOpen, implEnd + 1);

    // The match to read is the one inside the impl's method, and there must be
    // exactly one. Taking "the first `match self` in the impl" instead would
    // silently switch to any match placed before it: one returning well-formed
    // tuples for already-mapped kinds classifies without complaint, while the
    // real match, and any new kind in it, is never read at all.
    // Searched on a copy with the string literals blanked: `#[doc = "fn
    // error_info …"]` would otherwise be the hit, and the delimiter scan would
    // start inside an opaque token. Blanking keeps every offset, so the
    // position found still points into `body`, literals intact.
    // Exactly one definition, as with `match self` below. Two of them behind
    // mutually exclusive `cfg` attributes compile, only one surviving per
    // target, but the second would go unread while `unreadErrorInfo` counts it
    // covered for lying inside this impl: its kinds would never be compared.
    const searchableImpl = rustWithoutStrings.slice(implOpen, implEnd + 1);
    const methods = [...searchableImpl.matchAll(/\bfn (error_info|serialize)\b/g)].filter(
      (found) => {
        const after = scanTopLevel(
          searchableImpl,
          found.index,
          searchableImpl.length,
          (at) => "{;".includes(searchableImpl[at]),
          true,
        );
        return searchableImpl[after] === "{";
      },
    );
    if (methods.length !== 1) {
      throw new Error(
        `expected exactly one \`error_info\` or \`serialize\` definition in the impl for \`${owner}\`, found ${methods.length}`,
      );
    }
    const method = methods[0];
    const methodOpen = scanTopLevel(
      body,
      method.index,
      body.length,
      (at) => body[at] === "{",
      true,
    );
    const methodEnd = closeOf(body, methodOpen, true);
    // Counted on a copy with the string literals blanked as well: a template
    // legitimately containing the text `match self {` would otherwise count as
    // a second one and get the method rejected. Blanking keeps every offset,
    // so the position found still points into `body`, literals intact.
    const searchable = rustWithoutStrings.slice(implOpen + methodOpen, implOpen + methodEnd);
    const found = [...searchable.matchAll(/\bmatch self\s*\{/g)];
    if (found.length !== 1) {
      throw new Error(
        `expected exactly one \`match self\` in \`${owner}\`'s method, found ${found.length}`,
      );
    }
    const open = methodOpen + found[0].index + found[0][0].length - 1;
    const end = closeOf(body, open, true);

    // In an `error_info`, the match must BE the body. A conditional return
    // before it, or another tuple returned after it, emits a kind this file
    // never reads while the single-match check above still passes and
    // `unreadErrorInfo` still counts the method as covered. `serialize` is
    // excluded: it binds the match result and writes it out, and its body is
    // pinned whole by `serializationWiring`.
    if (method[1] === "error_info") {
      const outside =
        body.slice(methodOpen + 1, methodOpen + found[0].index) + body.slice(end + 1, methodEnd);
      if (!isTrailingNoise(outside)) {
        throw new Error(
          `\`${owner}\`'s error_info runs code outside its match: ${outside.trim().slice(0, 60)}`,
        );
      }
    }

    let i = open + 1;
    while (i < end) {
      const arrow = scanTopLevel(body, i, end, (at) => body.startsWith("=>", at), true);
      if (arrow === end) {
        const rest = body.slice(i, end).trim();
        if (rest) throw new Error(`unparsed tail in \`${owner}\`'s match: ${rest.slice(0, 60)}`);
        break;
      }
      // An arm may carry outer attributes; they are not part of the pattern and
      // would hide the binding a delegation has to call.
      let pattern = body.slice(i, arrow).trim();
      // An arm may be gated too: `#[cfg(test)] Self::Fixture(e) => …` ships
      // nowhere, and letting it delegate would demand an implementation that is
      // deliberately left out.
      let armTestOnly = false;
      for (;;) {
        const attribute = /^#\[[\s\S]*?\]\s*/.exec(withoutComments(pattern, true, true));
        if (!attribute) break;
        if (gatedToTests(/^(?:#\[[^\]]*\]\s*)*/.exec(pattern)?.[0] ?? "")) armTestOnly = true;
        pattern = pattern.slice(attribute[0].length);
      }
      const comma = scanTopLevel(body, arrow + 2, end, (at) => body[at] === ",", true);
      const variant = /^(?:Self|[\p{ID_Continue}:]+)::([\p{ID_Continue}]+)/u.exec(pattern);
      // A test-only implementation is still walked, so its method counts as
      // covered, but its arms emit nothing a user sees and stay out of the
      // comparisons. The walk has to go on: skipping the step below would spin
      // on the same arm forever.
      if (!testOnly && !armTestOnly) {
        arms.push({
          owner,
          variant: variant ? variant[1] : pattern.slice(0, 40),
          pattern,
          expression: body.slice(arrow + 2, comma).trim(),
        });
      }
      i = comma + 1;
    }
  }
  return { arms, spans };
}

/** Implementations whose last path segment collides with another's.
 *
 *  Reachability and delegation are matched on that last segment, so two
 *  `ServiceError` from different modules would merge: an implementation no
 *  `AppError` variant reaches would pass for reachable, its kinds would go on
 *  counting as emitted, and removing their stale arms would fail. Rust forbids
 *  two implementations of one trait for one type, so a shared last segment
 *  always means two distinct types. Refused rather than resolved: telling apart
 *  which `ServiceError` an unqualified path names is guesswork from the text.
 */
export function collidingPaths(spans: ImplSpan[]): string[] {
  const byName = new Map<string, string[]>();
  // `ErrorInfo` implementations only: several `Serialize for AppError` behind
  // mutually exclusive `cfg` attributes are legitimate, and every one of them
  // is read and checked by `serializationWiring`. Reachability, which is what
  // the merge would corrupt, concerns the payload types alone.
  // Serializer spans only are exempt: `AppError` could itself carry an
  // `ErrorInfo` implementation, and excluding it by name would let that helper
  // add kinds to the emitted set without the serializer ever using them.
  for (const span of spans.filter((entry) => entry.trait === "ErrorInfo" && !entry.testOnly)) {
    byName.set(span.owner, [...(byName.get(span.owner) ?? []), span.path]);
  }
  // Two implementations written the SAME way are mutually exclusive `cfg`
  // variants of one type, which is legitimate; two spellings under one name are
  // two types this file cannot tell apart.
  return [...byName]
    .map(([owner, paths]) => [owner, [...new Set(paths)]] as const)
    .filter(([, paths]) => paths.length > 1)
    .map(([owner, paths]) => `${owner} is written as ${paths.join(" and ")}`)
    .sort();
}
