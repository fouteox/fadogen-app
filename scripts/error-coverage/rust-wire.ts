import { attributeStack, gatedToTests, insideTestModule } from "./rust-cfg";
import { implementationHeaders, resolveAliasAll } from "./rust-impl";
import { closeOf, scanTopLevel, splitTopLevel } from "./scan";
import { rustSource, rustWithoutStrings } from "./sources";

/** Anomalies in the way `impl Serialize for AppError` writes the triple out.
 *
 *  Reading the match is not the whole story. What the frontend receives as
 *  `kind` is what the wire payload binds to that field: a literal there, or
 *  the wrong binding, sends every error out under a name no arm can match while
 *  every other check here still agrees with itself. This is the last link of
 *  the chain, between the match this file reads and the JSON the UI parses. */
export function serializationWiring(): string[] {
  // Every implementation, not the first one. `rustArms` already reads the arms
  // of all of them, and a second, cfg-gated serializer further down the file
  // could write a literal into `kind` on its platform while the first one
  // still shows the expected skeleton here.
  // Shipped implementations only. A `#[cfg(test)]` serializer may write a
  // snapshot string instead of the triple, which is valid where it lives and
  // reaches no frontend; holding it to the production shape would block it,
  // and reading it would describe a wire format nobody receives.
  const impls = implementationHeaders().filter(
    (impl) =>
      impl.trait === "Serialize" &&
      !gatedToTests(attributeStack(rustWithoutStrings, impl.index)) &&
      !insideTestModule(impl.index),
  );
  if (impls.length === 0) return ["no shipped `impl Serialize for AppError` to read"];
  return impls.flatMap((impl) => wiringOf(impl.open));
}

function wiringOf(at: number): string[] {
  const method = rustWithoutStrings.indexOf("fn serialize", at);
  const bodyOpen = scanTopLevel(
    rustSource,
    method,
    rustSource.length,
    (c) => rustSource[c] === "{",
    true,
  );
  const body = rustSource.slice(bodyOpen, closeOf(rustSource, bodyOpen, true) + 1);

  // Pin the derived payload too. Renaming a field through serde or changing
  // its type can alter the JSON even when the initializer is unchanged.
  const modules = [...rustWithoutStrings.matchAll(/\bmod\s+wire\s*\{/g)];
  if (modules.length !== 1) return ["expected one wire module"];
  const open = rustWithoutStrings.indexOf("{", modules[0].index);
  const payload = rustSource.slice(open, closeOf(rustSource, open, true) + 1).replace(/\s+/g, " ");
  const expected =
    "{ #[derive(serde::Serialize, specta::Type)] pub struct AppError { " +
    "pub kind: &'static str, pub message: &'static str, pub args: super::ErrorArgs, } }";
  if (payload !== expected) return [`unexpected AppError wire definition: ${payload}`];

  // Check shorthand field bindings and rule out early returns through a
  // different serializer. The match arms are checked individually elsewhere.
  if (!body.includes("match self")) return ["missing AppError match"];
  const matchOpen = body.indexOf("{", body.indexOf("match self"));
  const skeleton = (
    body.slice(0, matchOpen) +
    "{…}" +
    body.slice(closeOf(body, matchOpen, true) + 1)
  )
    .replace(/\s+/g, " ")
    .trim();
  const shape =
    "{ let (kind, message, args) = match self {…}; " +
    "wire::AppError { kind, message, args, } .serialize(serializer) }";
  return skeleton === shape ? [] : [`serialize does more than write the triple: ${skeleton}`];
}

/** Error types `AppError` can hold, one entry per variant. */
/** The type a payload ultimately holds, once the smart pointers that deref to
 *  it are peeled off. `Service(Box<ServiceError>)` reduces the size of the
 *  enum and changes nothing else: the arm still reaches `error_info` through
 *  the deref and emits the same kinds, so reading the container as the payload
 *  type would report the real one dead. Only pointers that deref to their
 *  content are peeled: `Vec<ServiceError>` is not one error, and an arm
 *  holding one cannot delegate to it. Returns null for anything else, which
 *  leaves the variant unread rather than read as the wrong type. */
function unwrapped(payload: string): string | null {
  let current = payload.trim();
  for (;;) {
    const generic = /^([\p{ID_Continue}:]+)\s*<([\s\S]+)>$/u.exec(current);
    if (!generic) return /^[\p{ID_Continue}:]+$/u.test(current) ? current : null;
    if (!["Box", "Rc", "Arc"].includes(generic[1].split("::").pop() as string)) return null;
    current = generic[2].trim();
  }
}

function appErrorVariants(): { variant: string; type: string }[] {
  // Any visibility: `pub(crate) enum AppError` declares the same variants.
  const declaration = /^(?:pub(?:\((?:in\s+)?[\w:\s]+\))?\s+)?enum AppError \{/m.exec(
    rustWithoutStrings,
  );
  if (!declaration) throw new Error("no `enum AppError` in error.rs");
  const at = declaration.index;
  // Read on the string-blanked view: a variant's `#[doc = "Use ] here"]` holds
  // a bracket that is text, and the attribute pattern below would end there and
  // reject the variant. Only names are needed here, never a literal.
  return splitTopLevel(rustWithoutStrings, rustWithoutStrings.indexOf("{", at), true).flatMap(
    (variant) => {
      // Only the newtype shape carries a payload. A variant without one cannot
      // delegate, its arm building the triple itself, and reachability needs
      // payload types for delegating arms alone.
      // Attributes may sit on the variant and on its payload alike; none of them
      // names the type, `#[from]` included.
      const parsed =
        /^(?:#\[[^\]]*\]\s*)*([\p{ID_Continue}]+)\((?:\s*#\[[^\]]*\])*\s*([\p{ID_Continue}:<>\s]+?)\s*\)$/u.exec(
          variant,
        );
      if (!parsed) return [];
      // A `cfg(test)` variant reaches no shipped build: its payload cannot be
      // demanded a production implementation, exactly as the arm scanner
      // leaves its arm out. Mutually exclusive declarations may reuse a name,
      // and reachability matches on the name alone.
      if (gatedToTests(/^(?:#\[[^\]]*\]\s*)*/.exec(variant.trim())?.[0] ?? "")) return [];
      const written = unwrapped(parsed[2]);
      if (written === null) return [];
      // One entry per reachable target: a payload named through a `cfg`-split
      // alias stands for a different type on each platform, and both of their
      // implementations are live.
      return resolveAliasAll(written.split("::").pop() as string).map((type) => ({
        variant: parsed[1],
        type,
      }));
    },
  );
}

/** `ErrorInfo` implementations no `AppError` variant reaches, and variants
 *  with no implementation.
 *
 *  Kinds are harvested from every `impl ErrorInfo` in the file, which assumes
 *  each one is reachable. Drop the `AppError::Service` variant and its
 *  serialization arm while leaving `impl ErrorInfo for ServiceError` behind,
 *  and its thirty kinds keep counting as emitted: a `translateAppError` arm for
 *  any of them then passes for live while the backend can no longer produce it.
 *
 *  Reachability is read one level deep, from the variants of `AppError` itself,
 *  which is where this file is self-sufficient. An implementation reached only
 *  through a nested delegation would be reported here rather than assumed
 *  reachable: resolving those would mean parsing domain enums this file never
 *  opens, and a check that says plainly what it does not know beats a guess. */
export function unreachableImplementations(sources: string[], delegating: Set<string>): string[] {
  // Reachability follows the serializer's arms, not the enum's variants. A
  // variant can stay in `AppError` while its arm stops delegating and returns
  // a tuple of its own: the payload's implementation is then dead, yet holding
  // its type would keep counting its kinds as emitted, so stale frontend arms
  // would pass and removing them would fail CI instead.
  const held = new Set(
    appErrorVariants()
      .filter((entry) => delegating.has(entry.variant))
      .map((entry) => entry.type),
  );
  // The list already holds `ErrorInfo` owners only, so no name has to be
  // excluded here: `AppError` carrying its own `ErrorInfo` implementation is a
  // helper the serializer may never use, and it has to answer for reachability
  // like any other.
  const implemented = new Set(sources);
  return [
    ...[...implemented]
      .filter((type) => !held.has(type))
      .map((type) => `impl ErrorInfo for ${type}: no AppError arm delegates to it`),
    ...[...held]
      .filter((type) => !implemented.has(type))
      .map((type) => `AppError delegates to ${type}: no \`impl ErrorInfo\` read for it`),
  ].sort();
}
