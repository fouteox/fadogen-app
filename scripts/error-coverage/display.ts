import { I18N_ENTRY } from "./i18next";
import { readFileSync } from "node:fs";
import { closeOf, moduleIndexOf, withoutComments } from "./scan";
import { GUARD_FILE, TS_FILE, tsSource } from "./sources";

/** Anomalies in the frontend path between an AppError and the text displayed.
 *
 *  Every check on the switch assumes two things this file never looked at.
 *  That `getErrorMessage` still routes an AppError through `translateAppError`:
 *  returning `error.message` directly compiles, keeps every arm in place, and
 *  hands the user the Rust template again, placeholders and all, which is the
 *  defect this whole file exists for. And that `interp` still coerces a value
 *  into what i18next will substitute: it is the callee every arm passes its
 *  values through, and this file takes calling it as proof the value arrives
 *  intact.
 *
 *  Both are pinned by shape rather than executed. Reading the source is what
 *  this guard does; running the mapper would mean standing up i18next and its
 *  resources, and a helper of two lines is cheaper to pin than to host. A
 *  legitimate rewrite of either one fails here and is confirmed by hand. */
export function displayPathWiring(): string[] {
  const flat = (text: string) => text.replace(/\s+/g, " ").trim();
  const anomalies: string[] = [];

  // The `i18n` the arms call has to be the instance `i18nextWiring` inspects.
  // Repointed at any other module exposing a `t`, every arm below still reads
  // correctly while the messages come from something unconfigured: raw keys,
  // or placeholders never substituted. i18next's default export IS that
  // singleton, and so is the entry module's, which re-exports it.
  const binding = /^import\s+(\w+)\s+from\s*"([^"]+)"/m.exec(
    [...tsSource.matchAll(/^import\s+\w+\s+from\s*"[^"]+"/gm)].find((found) =>
      /^import\s+i18n\s/.test(found[0]),
    )?.[0] ?? "",
  );
  if (!binding) anomalies.push(`${TS_FILE} no longer imports \`i18n\``);
  else if (!["i18next", "@/i18n", "../i18n"].includes(binding[2])) {
    anomalies.push(`${TS_FILE} binds \`i18n\` to ${binding[2]}, not the configured instance`);
  } else if (binding[2] !== "i18next") {
    // Through the entry module, what it exports by default has to be the very
    // instance it initialises. Re-exporting another one leaves `i18nextWiring`
    // validating a singleton nobody calls, while every arm here reaches an
    // instance with no resources: raw keys, or the Rust template again.
    const entry = withoutComments(readFileSync(I18N_ENTRY, "utf8"), false, false);
    const initialised = /import\s+(\w+)\s+from\s*"i18next"/.exec(entry);
    const exported = /^export\s+default\s+(\w+)\s*;/m.exec(entry);
    if (!exported || !initialised || exported[1] !== initialised[1]) {
      anomalies.push(`${I18N_ENTRY} no longer exports by default the instance it initialises`);
    }
  }

  // The guard that decides whether the mapping runs at all, read like `interp`
  // below: repointed at another module, or narrowed so it rejects what the
  // backend sends, `getErrorMessage` falls through to its generic-object
  // branch and returns the raw Rust template. Every kind assertion here would
  // still pass while the user reads `{{detail}}` again, the very defect #97
  // fixed.
  const guardImport = /^import\s*\{([^}]*)\}\s*from\s*"([^"]+)"/m.exec(
    [...tsSource.matchAll(/^import\s*\{[^}]*\}\s*from\s*"[^"]+"/gm)].find((found) =>
      /\bisAppError\b/.test(found[0]),
    )?.[0] ?? "",
  );
  // The member actually bound, not the local name: `import
  // { rejectsBackendErrors as isAppError }` leaves the branch below reading
  // exactly as expected while the guard it calls is another function entirely,
  // and the one this file goes on to inspect is never used.
  const boundToGuard = (guardImport?.[1] ?? "")
    .split(",")
    .some((entry) => entry.trim() === "isAppError");
  if (!guardImport) anomalies.push(`${TS_FILE} no longer imports \`isAppError\``);
  else if (!["@/types", "../types"].includes(guardImport[2])) {
    anomalies.push(`${TS_FILE} binds \`isAppError\` to ${guardImport[2]}, not the shared guard`);
  } else if (!boundToGuard) {
    anomalies.push(`${TS_FILE} binds \`isAppError\` to another export: ${guardImport[1].trim()}`);
  } else {
    const guardSource = withoutComments(readFileSync(GUARD_FILE, "utf8"));
    const guardAt = moduleIndexOf(guardSource, "export function isAppError(err: unknown): err is ");
    const guard =
      guardAt === -1
        ? null
        : /^export function isAppError\(err: unknown\): err is \w+ \{([\s\S]*?)\n\}/.exec(
            guardSource.slice(guardAt),
          );
    if (!guard) anomalies.push(`no \`isAppError\` in ${GUARD_FILE} to read`);
    else if (
      flat(guard[1]) !==
      'return ( typeof err === "object" && err !== null && "kind" in err && "message" in err && ' +
        'typeof (err as { kind: unknown }).kind === "string" && ' +
        'typeof (err as { message: unknown }).message === "string" );'
    ) {
      anomalies.push(`isAppError no longer accepts what the backend sends: ${flat(guard[1])}`);
    }
  }

  const interpAt = moduleIndexOf(tsSource, "function interp(value: unknown): string {");
  const interp =
    interpAt === -1
      ? null
      : /^function interp\(value: unknown\): string \{([\s\S]*?)\n\}/.exec(
          tsSource.slice(interpAt),
        );
  if (!interp) anomalies.push("no `interp` helper to read");
  else if (flat(interp[1]) !== 'return value == null ? "" : String(value);') {
    anomalies.push(`interp no longer coerces the value as this guard assumes: ${flat(interp[1])}`);
  }

  // The switch reads `kind`, and nothing so far said which argument that name
  // is bound to. `(_kind: string, args: …, kind = "database")` compiles, keeps
  // the two-argument call valid, and makes every error take the `database` arm
  // while all the clauses stay in place and readable.
  const mapperAt = moduleIndexOf(tsSource, "function translateAppError(");
  const mapper =
    mapperAt === -1
      ? null
      : /^function translateAppError\(([\s\S]*?)\): string \| null \{/.exec(
          tsSource.slice(mapperAt),
        );
  if (!mapper) anomalies.push("no `translateAppError` signature to read");
  else if (flat(mapper[1]) !== "kind: string, args: Record<string, unknown>") {
    anomalies.push(`translateAppError no longer takes (kind, args): ${flat(mapper[1])}`);
  }

  // Same reason as the mapper's own signature, one level up: a parameter named
  // `translateAppError`, defaulted, shadows the module helper while every
  // two-argument call site keeps using the default and the pinned branch below
  // stays textually identical.
  const displayAt = moduleIndexOf(tsSource, "export function getErrorMessage(");
  const display =
    displayAt === -1
      ? null
      : /^export function getErrorMessage\(([\s\S]*?)\): string \{/.exec(tsSource.slice(displayAt));
  if (!display) anomalies.push("no `getErrorMessage` signature to read");
  else if (flat(display[1]) !== "error: unknown, fallback: string") {
    anomalies.push(`getErrorMessage no longer takes (error, fallback): ${flat(display[1])}`);
  }

  const at = moduleIndexOf(tsSource, "export function getErrorMessage(");
  if (at === -1) anomalies.push("no `getErrorMessage` to read");
  else {
    const open = tsSource.indexOf("{", at);
    const body = tsSource.slice(open, closeOf(tsSource, open) + 1);
    // The branch must be the FIRST thing the function does. An earlier one on
    // the same shape (`if (isAppError(error) && error.kind === "…") return
    // error.message;`) leaves this one untouched further down, so looking for
    // it anywhere in the body would still find it while that kind reaches the
    // user as the raw template.
    const routed =
      "{ if (isAppError(error)) { " +
      "return translateAppError(error.kind, error.args ?? {}) ?? error.message; }";
    if (!flat(body).startsWith(routed)) {
      anomalies.push(
        "getErrorMessage no longer opens by routing an AppError through translateAppError",
      );
    }
  }
  return anomalies;
}
