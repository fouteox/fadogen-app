import { STRING_LITERAL, literalValue, placeholdersOf } from "./literals";
import { collidingPaths, rustArms } from "./rust-arms";
import { unreadErrorInfo } from "./rust-coverage";
import { closeOf, splitTopLevel } from "./scan";

interface RustKind {
  kind: string;
  /** Message template, as the literal is written in the source. */
  template: string;
  /** `ErrorArgs` variant the arm builds. */
  argsVariant: string;
  origin: string;
}

/** Classifies each arm as a kind, as a delegation to another `error_info`, or
 *  as a shape this file does not know. `sources` names the impls the arms were
 *  read from, so a renamed impl shows up as coverage lost rather than as
 *  nothing at all. */
export function rustKinds(): {
  kinds: RustKind[];
  unrecognized: string[];
  sources: string[];
  /** Owners of the `ErrorInfo` implementations, for reachability. */
  errorInfoOwners: string[];
  unread: string[];
  delegating: Set<string>;
} {
  const kinds: RustKind[] = [];
  const unrecognized: string[] = [];
  const delegating = new Set<string>();
  const { arms, spans } = rustArms();

  for (const arm of arms) {
    const origin = `${arm.owner}::${arm.variant}`;
    // `Self::Infra(e) => e.error_info()` and friends carry no kind of their
    // own: the kinds they forward to are collected from the impl they name.
    const delegation = /^([\p{ID_Continue}]+)\.error_info\(\)$/u.exec(arm.expression);
    if (delegation) {
      // The receiver has to be what the pattern binds. `Self::Infra(_payload)
      // => e.error_info()` reads as a delegation and would mark `InfraError`
      // reachable on the variant name alone, while the payload is never
      // consulted: its kinds would go on counting as emitted and removing
      // their stale frontend arms would fail instead.
      // The enum may be spelled out instead of `Self`, which matches the same
      // variant: `AppError::Infra(e)` and `Self::Infra(e)` bind alike.
      const bound =
        /^(?:Self|[\p{ID_Continue}:]+)::[\p{ID_Continue}]+\(\s*([\p{ID_Continue}]+)\s*\)$/u.exec(
          arm.pattern,
        );
      if (!bound || bound[1] !== delegation[1]) {
        unrecognized.push(
          `${origin}: delegates to \`${delegation[1]}\`, which its pattern does not bind`,
        );
        continue;
      }
      if (arm.owner === "AppError") delegating.add(arm.variant);
      continue;
    }

    // The tuple must BE the arm, closing parenthesis last. `(…).remap()` opens
    // like the expected shape, and reading only the tuple would validate one
    // the arm discards while an extension method returns another kind
    // altogether. Same reason the constructor below must fill its element.
    if (
      !arm.expression.startsWith("(") ||
      closeOf(arm.expression, 0, true) !== arm.expression.length - 1
    ) {
      unrecognized.push(
        `${origin}: expected a tuple or a delegation, got \`${arm.expression.slice(0, 60)}\``,
      );
      continue;
    }
    const parts = splitTopLevel(arm.expression, 0, true);
    if (parts.length !== 3) {
      unrecognized.push(`${origin}: expected (kind, template, args), got ${parts.length} elements`);
      continue;
    }
    const [kind, template, args] = parts;
    if (!STRING_LITERAL.test(kind) || !STRING_LITERAL.test(template)) {
      unrecognized.push(
        `${origin}: kind and template must be string literals, got \`${kind}\`, \`${template}\``,
      );
      continue;
    }
    // The constructor must BE the element, not merely open it:
    // `ErrorArgs::Name { name }.redact()` would record `Name` while an
    // inherent method returns something else entirely, and the template, the
    // frontend arm and the recorded variant would go on agreeing about fields
    // the backend never sends.
    // The constructor may be qualified, `crate::error::ErrorArgs::Detail`
    // building exactly the same value as the bare spelling.
    const argsVariant = /^(?:[\p{ID_Continue}:]*::)?ErrorArgs::([\p{ID_Continue}]+)\s*\{/u.exec(
      args.normalize("NFC"),
    );
    if (!argsVariant || closeOf(args, args.indexOf("{"), true) !== args.length - 1) {
      unrecognized.push(
        `${origin}: expected an ErrorArgs constructor filling the element, got \`${args.slice(0, 60)}\``,
      );
      continue;
    }
    const { malformed } = placeholdersOf(literalValue(template), true);
    if (malformed.length > 0) {
      unrecognized.push(
        `${origin}: template holds unreadable placeholders ${malformed.join(", ")}`,
      );
      continue;
    }
    kinds.push({
      kind: literalValue(kind),
      template: literalValue(template),
      argsVariant: argsVariant[1],
      origin,
    });
  }
  return {
    kinds,
    unrecognized,
    sources: [...new Set(arms.map((arm) => arm.owner))],
    errorInfoOwners: [
      ...new Set(
        spans
          .filter((span) => span.trait === "ErrorInfo" && !span.testOnly)
          .map((span) => span.owner),
      ),
    ],
    unread: [...unreadErrorInfo(spans), ...collidingPaths(spans)],
    delegating,
  };
}
