import { holdsOutsideTests } from "./rust-cfg";
import { serdeSerializeNames } from "./rust-impl";
import { splitTopLevel, withoutComments } from "./scan";
import { rustSource, rustWithoutStrings } from "./sources";

/** Reserved i18next argument names whose Rust type cannot carry what the
 *  runtime needs of them. */
export const reservedFieldTypes: string[] = [];

/** Container-level serde attributes on `ErrorArgs` that this file cannot
 *  account for.
 *
 *  The field names below are read from the declaration, with per-field
 *  `rename` applied. A container rule renames them too: `rename_all_fields`
 *  or a tagged representation would change what the frontend actually
 *  receives while the declaration still reads the same, and the checks on
 *  both sides would go on agreeing about names no longer serialized. Only
 *  the attribute in place today is accepted; anything else has to be looked
 *  at rather than assumed harmless. */
const ACCEPTED_SERDE_CONTAINER_ATTRIBUTES = ["untagged"];

/** Non-serde attributes on `ErrorArgs` known to rename nothing. */
const ACCEPTED_CONTAINER_ATTRIBUTES = ["derive", "doc"];

export function errorArgsContainerRules(): string[] {
  // Module scope, the declaration opening its line: a fixture enum of the same
  // name declared in a nested module would otherwise be the one read, and its
  // fields checked in place of the real ones.
  const found = /^(?:pub(?:\((?:in\s+)?[\w:\s]+\))?\s+)?enum ErrorArgs \{/m.exec(
    rustWithoutStrings,
  );
  if (!found) throw new Error("no module-level `enum ErrorArgs` in error.rs");
  const declaration = found.index;
  // From the start of the declaration LINE: `enum` is preceded by
  // `pub(crate) `, and walking back from the keyword itself stops on that
  // closing parenthesis before reaching a single attribute.
  const at = rustSource.lastIndexOf("\n", declaration) + 1;

  // Attributes are read by walking back from the declaration and matching
  // brackets, never line by line: `#[serde(\n  untagged,\n  rename_all_fields
  // = "…"\n)]` puts a bare `)]` on the line above the declaration, and a
  // line-shaped reader stops there having reported nothing, which is exactly
  // the case this check exists for.
  const rules: string[] = [];
  let derived = false;
  let untagged = false;
  let i = at;
  for (;;) {
    // Comments are blanks by now, so this one loop steps over them too,
    // wherever they sit: whole lines, trailing halves, or blocks between two
    // attributes. Four separate defects lived here before that.
    while (i > 0 && /\s/.test(rustSource[i - 1])) i--;
    if (rustSource[i - 1] !== "]") break;
    // Brackets are matched on the string-blanked view: `#[doc = "Voir [name"]`
    // holds a bracket that is text, and counting it stops the walk short of
    // the attributes above. The attribute itself is sliced from `rustSource`
    // just below, literals intact.
    let depth = 0;
    let open = i - 1;
    for (; open >= 0; open--) {
      if (rustWithoutStrings[open] === "]") depth++;
      else if (rustWithoutStrings[open] === "[") {
        depth--;
        if (depth === 0) break;
      }
    }
    if (open < 1 || rustSource[open - 1] !== "#") break;
    const attribute = rustSource.slice(open + 1, i - 1);
    // Two shapes: `name(…)` and `name = value`, the latter being how `doc` and
    // friends are written. Both are named, and the name is what decides.
    const named = /^\s*(\w+)\s*[(=]/.exec(attribute);
    if (!named) {
      rules.push(
        `ErrorArgs carries \`#[${attribute.trim().slice(0, 40)}]\`, which this guard cannot read`,
      );
    } else if (named[1] === "serde" && attribute.includes("(")) {
      for (const rule of splitTopLevel(attribute, attribute.indexOf("("), true)) {
        if (rule === "untagged") untagged = true;
        if (!ACCEPTED_SERDE_CONTAINER_ATTRIBUTES.includes(rule)) {
          rules.push(
            `ErrorArgs carries \`#[serde(${rule})]\`, whose effect on field names is unread`,
          );
        }
      }
    } else if (!ACCEPTED_CONTAINER_ATTRIBUTES.includes(named[1])) {
      // `cfg_attr` is what makes this branch necessary: it wraps a serde rule
      // under a platform condition, so the outer name is not `serde` and the
      // rule inside would go unread while renaming every field on that
      // platform. Nothing unclassified is assumed harmless.
      rules.push(`ErrorArgs carries \`#[${named[1]}(…)]\`, whose effect on field names is unread`);
    }
    i = open - 1;
    if (named && named[1] === "derive") {
      // `serde::Serialize` derives just as well as `Serialize`, so the last
      // path segment is what counts; comparing the whole entry reported the
      // derive missing on a file that still had it. Bare, the name has to be
      // serde's, which `serdeBindsSerialize` decides.
      derived ||= splitTopLevel(attribute, attribute.indexOf("("), true).some((entry) => {
        const name = entry.trim();
        return name === "serde::Serialize" || serdeSerializeNames().has(name);
      });
    }
  }
  // Narrowing the Serialize scan to AppError left this open: replace the
  // derive with a hand-written `impl Serialize for ErrorArgs` and the fields
  // read from the declaration stop describing what is sent, while nothing here
  // would look at that impl. The derived serializer is what makes the
  // declaration authoritative, so it has to still be there, and alone.
  if (!derived) rules.push("ErrorArgs no longer derives its serializer");
  // Present, not merely tolerated: without it serde tags each variant by name
  // and nests its fields under it, so `args.detail` finds nothing while every
  // field and template check here still agrees.
  if (!untagged) rules.push("ErrorArgs is no longer `#[serde(untagged)]`");
  if (/impl (?:[\w:]*::)?Serialize for ErrorArgs\b/.test(rustWithoutStrings)) {
    rules.push("ErrorArgs has a hand-written Serialize this guard does not read");
  }
  return rules;
}

/** Field names each `ErrorArgs` variant serializes, serde renames applied.
 *  The renamed name is the one the frontend reads off `args`, so it is the
 *  only one worth comparing against a template placeholder. */
export function errorArgsVariants(): Map<string, string[][]> {
  const found = /^(?:pub(?:\((?:in\s+)?[\w:\s]+\))?\s+)?enum ErrorArgs \{/m.exec(
    rustWithoutStrings,
  );
  if (!found) throw new Error("no module-level `enum ErrorArgs` in error.rs");
  const at = found.index;
  const open = rustWithoutStrings.indexOf("{", at);

  const variants = new Map<string, string[][]>();
  for (const variant of splitTopLevel(rustSource, open, true)) {
    // A variant may carry attributes too. Documentation changes nothing to the
    // untagged serialization; any other rule is refused, as on the fields.
    let head = variant.trim();
    let headBlanked = withoutComments(head, true, true);
    let testGated = false;
    for (;;) {
      const bounds = /^#\[([\s\S]*?)\]\s*/.exec(headBlanked);
      if (!bounds) break;
      const inside = head.slice(2, bounds[1].length + 2).trim();
      // `doc = "…"` and `doc(alias = "…")` both document and neither renames.
      // A platform `cfg` neither renames nor reshapes: the variant ships on its
      // target, exactly as the arm scanner keeps platform-gated arms. A
      // `cfg(test)` variant ships nowhere, and is dropped below.
      const condition = /^cfg\s*\(([\s\S]*)\)$/.exec(inside);
      const shipsOutsideTests = condition ? holdsOutsideTests(condition[1]) : false;
      if (condition && !shipsOutsideTests) {
        testGated = true;
      } else if (!condition && !/^doc\s*[=(]/.test(inside)) {
        throw new Error(`unsupported ErrorArgs variant attribute: #[${inside.slice(0, 40)}]`);
      }
      head = head.slice(bounds[0].length);
      headBlanked = headBlanked.slice(bounds[0].length);
    }
    // Normalized like the fields: rustc canonicalizes both the declaration and
    // the constructor that names it, so the two must be compared in one form.
    const named = /^([\p{ID_Continue}]+)\s*\{/u.exec(head.normalize("NFC"));
    if (!named) throw new Error(`unsupported ErrorArgs variant: ${variant.slice(0, 60)}`);
    const fields = splitTopLevel(head, head.indexOf("{"), true).map((field) => {
      // A field may carry several attributes. `serde(rename = "…")` is the one
      // that decides the serialized name; `doc` and the like change nothing and
      // must not make the field unreadable, a documentation-only change having
      // no business failing this suite. Any other serde rule is refused, since
      // it could rename or drop the field.
      let rest = field.trim();
      // Attribute boundaries are found on a blanked copy of the same length, a
      // `#[doc = "Identifier ] shown"]` holding a bracket that is text; the
      // attribute itself is sliced from the field, literals intact, since
      // `serde(rename = "…")` carries its name in one.
      let blanked = withoutComments(rest, true, true);
      let renamed: string | undefined;
      for (;;) {
        const bounds = /^#\[([\s\S]*?)\]\s*/.exec(blanked);
        if (!bounds) break;
        const attribute = [rest.slice(0, bounds[0].length), rest.slice(2, bounds[1].length + 2)];
        blanked = blanked.slice(bounds[0].length);
        // Not normalized: serde emits this string verbatim, so the key the
        // frontend reads is exactly what is written here. Only declared
        // identifiers, which rustc canonicalizes, are normalized.
        const rename = /^serde\(rename = "([\p{ID_Continue}]+)"\)$/u.exec(attribute[1].trim());
        if (rename) renamed = rename[1];
        else if (!/^doc\s*[=(]/.test(attribute[1].trim())) {
          throw new Error(`unsupported ErrorArgs field attribute: ${attribute[0].trim()}`);
        }
        rest = rest.slice(attribute[0].length);
      }
      // `r#type` is how a field takes a keyword for a name; the serialized name
      // is the one without the prefix, and a `serde(rename)` overrides it.
      // Normalized: rustc canonicalizes identifiers to NFC, so that is the key
      // serde emits. Keeping the source spelling would let a decomposed field
      // agree with a decomposed template and a decomposed property while the
      // JSON carries the composed name and interpolation comes out empty.
      const named = /^(?:r#)?([\p{ID_Continue}]+)\s*:\s*([\s\S]+)$/u.exec(rest.normalize("NFC"));
      if (!named) throw new Error(`unsupported ErrorArgs field: ${field.slice(0, 60)}`);
      const serialized = renamed ?? named[1];
      // `count` is what i18next picks a plural form on, and it picks on a
      // number. Declared `String` here it serializes as a string, the mapper's
      // `Number` turns it into `NaN`, and the form served has nothing to do
      // with the value the backend meant.
      if (
        serialized === "count" &&
        !/^(?:u|i)(?:8|16|32|64|128|size)$|^f(?:32|64)$/.test(named[2].trim())
      ) {
        reservedFieldTypes.push(
          `ErrorArgs \`count\` is declared \`${named[2].trim()}\`, which is not numeric`,
        );
      }
      return serialized;
    });
    // A `cfg(test)` variant is compiled for no shipped target: keeping it here
    // would let a fixture stand in for the real payload of a mapped kind.
    // Every declaration of the name is kept, not the last one: mutually
    // exclusive gates may declare `Detail` with different fields, each valid
    // on its target, and overwriting by name would check the arms against one
    // platform while the other serializes nothing for `args.detail`.
    if (!testGated) variants.set(named[1], [...(variants.get(named[1]) ?? []), fields]);
  }
  return variants;
}
