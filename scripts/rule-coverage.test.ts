import { readFileSync } from "node:fs";
import { describe, expect, test } from "bun:test";

// OCR resolves `.opencodereview/rule.json` first-match-wins ACROSS project
// rules: a narrower path never inherits from a broader one, and
// `merge_system_rule` only merges the built-in language rule. A block added to
// a broad rule therefore disappears silently from every earlier rule whose
// path is narrower. That has already happened once: the anti-lockout
// sequencing block was added to `src-tauri/ansible/**` and not to the
// templates rule it shadows, which covers the file that closes direct SSH.
//
// This test replaces the "keep them in sync" comment with a check. It uses the
// real tree rather than reasoning about glob containment: for every tracked
// file it resolves the winning rule, then asserts that rule carries the blocks
// of every rule it shadows.

interface Rule {
  path: string;
  rule: string;
  merge_system_rule?: boolean;
}

const RULE_FILE = ".opencodereview/rule.json";

/** A block deliberately left out of a shadowing rule, with the reason why.
 *  `block` must be the COMPLETE normalized text of the omitted block: matching
 *  on an opening sentence would let a block gain a new invariant while the old
 *  exemption keeps suppressing it whole. */
const EXEMPTIONS: { rule: string; block: string; because: string }[] = [
  {
    rule: "docs/adr/**/*.md",
    block:
      "Documentation. Review these against the repository as it stands, not only against code changed in the same commit: a documentation-only commit is the common case and has no changed code to compare against. Open the files, commands and symbols the text names and check they exist as described. Report statements that are factually wrong: stale commands, renamed files, removed flags, described behaviour that no longer exists. Ignore prose style, tone and typos.",
    because:
      "the ADR rule states its own, narrower contract; the generic one asks to report wrong statements where the ADR rule asks for silence on a well-formed record",
  },
  {
    rule: "docs/agents/provisioning.md",
    block:
      "Documentation. Review these against the repository as it stands, not only against code changed in the same commit: a documentation-only commit is the common case and has no changed code to compare against. Open the files, commands and symbols the text names and check they exist as described. Report statements that are factually wrong: stale commands, renamed files, removed flags, described behaviour that no longer exists. Ignore prose style, tone and typos.",
    because:
      "the guide rule carries the same factual-drift check in the stricter instruction-file form, plus its own removal check",
  },
  {
    rule: "{CONTEXT.md,AGENTS.md,CLAUDE.md,docs/agents/**/*.md}",
    block:
      "Documentation. Review these against the repository as it stands, not only against code changed in the same commit: a documentation-only commit is the common case and has no changed code to compare against. Open the files, commands and symbols the text names and check they exist as described. Report statements that are factually wrong: stale commands, renamed files, removed flags, described behaviour that no longer exists. Ignore prose style, tone and typos.",
    because:
      "the instruction-file rule already carries the same factual-drift check in a stricter form",
  },
];

/** A rule that deliberately turns merge_system_rule off while shadowing a rule
 *  that has it on, with the reason why. */
const SYSTEM_RULE_EXEMPTIONS: { rule: string; because: string }[] = [
  {
    rule: "{**/Cargo.lock,**/bun.lock,uv.lock}",
    because: "lockfiles are reviewed as a diff of resolved versions, not as a language",
  },
  {
    rule: "docs/adr/**/*.md",
    because: "the ADR rule states its own contract; a Markdown language rule would only add noise",
  },
  {
    rule: "docs/agents/provisioning.md",
    because: "same as the other documentation rules: prose, judged on its invariants",
  },
  {
    rule: "{CONTEXT.md,AGENTS.md,CLAUDE.md,docs/agents/**/*.md}",
    because: "instruction files are judged on factual drift, not on Markdown form",
  },
  {
    rule: "**/*.md",
    because: "documentation is judged on facts, not on Markdown form",
  },
  {
    rule: ".opencodereview/rule.json",
    because:
      "reviewing this file is about first-match resolution, not JSON syntax; the built-in JSON rule would only add noise",
  },
];

/** OCR drops binaries at its first gate, before any rule is resolved, and it
 *  decides by CONTENT, not by suffix. Model the same test: a NUL byte in the
 *  head of the file, the heuristic git itself uses. A suffix list would keep a
 *  `.bin` fixture in the candidate set, where a matching rule would then look
 *  alive on a file OCR never resolves, and would drop a textual fixture that
 *  happens to carry a listed extension. */
const binaryCache = new Map<string, boolean>();
function isBinary(file: string): boolean {
  const cached = binaryCache.get(file);
  if (cached !== undefined) return cached;
  let verdict = false;
  try {
    const head = readFileSync(file).subarray(0, 8192);
    verdict = head.includes(0);
  } catch {
    // Unreadable (a broken symlink, a file removed since `git ls-files`):
    // treat it as text so it still has to be covered or excluded with a
    // reason, rather than vanishing from every assertion.
    verdict = false;
  }
  binaryCache.set(file, verdict);
  return verdict;
}

/** Reviewable files that deliberately have no project rule, with the reason. */
/** Every pattern in rule.json's `exclude` must appear here with its reason.
 *  Without this, adding a critical path to `exclude` removes it from every
 *  assertion below and the suite stays green while OCR stops reviewing it. */
const EXCLUSION_REASONS: { pattern: string; because: string }[] = [
  { pattern: "src/bindings.ts", because: "generated by tauri-specta at app start" },
  { pattern: "src/routeTree.gen.ts", because: "generated by TanStack Router at app start" },
  { pattern: "src-tauri/gen/**", because: "generated by the Tauri tooling" },
  { pattern: "dist/**", because: "build output" },
  { pattern: "src/i18n/i18next.d.ts", because: "generated by the i18next extractor" },
  { pattern: "src/i18n/resources.d.ts", because: "generated by the i18next extractor" },
  {
    pattern: "docs/testing/windows-wsl-bench-runs/**",
    because:
      "raw GitHub Actions run logs kept verbatim as evidence, cited line by line by the Windows WSL bench note and ADR 0025, never rewritten",
  },
  {
    pattern: "docs/testing/windows-placement-bench-runs/**",
    because:
      "raw logs of the Windows placement bench kept as the script wrote them, cited line by line by its note and ADR 0014, never rewritten",
  },
  {
    pattern: "docs/testing/windows-code-bench-runs/**",
    because:
      "raw log of the Windows code bench kept as the script wrote it, cited line by line by its note, never rewritten",
  },
  {
    pattern: "docs/testing/ubuntu-2604-bench-runs/**",
    because:
      "raw Tart bench logs kept verbatim as evidence, cited by the Ubuntu 26.04 bench note and ADR 0025, never rewritten",
  },
  {
    pattern: "scripts/tests/golden/**",
    because:
      "golden renderer output compared byte for byte, reviewed through the tests that read it",
  },
  {
    pattern: "src-tauri/src/domain/servers/deployment/testdata/**",
    because:
      "golden site configuration compared byte for byte, reviewed through the test that reads it",
  },
];

const UNCOVERED_EXEMPTIONS: { file: string; because: string }[] = [
  { file: ".vscode/extensions.json", because: "editor suggestion list, no runtime effect" },
  { file: ".gitattributes", because: "git metadata, reviewed as part of the diff it affects" },
  { file: ".gitignore", because: "git metadata, reviewed as part of the diff it affects" },
  {
    file: "src-tauri/.gitignore",
    because: "git metadata, reviewed as part of the diff it affects",
  },
  { file: "LICENSE", because: "legal text, not reviewed for engineering conventions" },
  {
    file: "src-tauri/icons/android/mipmap-anydpi-v26/ic_launcher.xml",
    because: "emitted by the Tauri icon tooling alongside the PNGs",
  },
  {
    file: "src-tauri/icons/android/values/ic_launcher_background.xml",
    because: "emitted by the Tauri icon tooling alongside the PNGs",
  },
  {
    file: "src/assets/logo.svg",
    because: "vector artwork, reviewed by looking at the rendered logo and icons",
  },
  {
    file: "src/assets/tray-icon.svg",
    because: "vector artwork, reviewed by looking at the rendered logo and icons",
  },
  {
    file: "src/assets/Fadogen.icon/Assets/01-case.svg",
    because: "vector artwork, reviewed by looking at the rendered logo and icons",
  },
  {
    file: "src/assets/Fadogen.icon/Assets/02-wheel.svg",
    because: "vector artwork, reviewed by looking at the rendered logo and icons",
  },
  {
    file: "src/assets/Fadogen.icon/Assets/03-crank.svg",
    because: "vector artwork, reviewed by looking at the rendered logo and icons",
  },
  {
    file: "src/assets/Fadogen.icon/Assets/04-grip.svg",
    because: "vector artwork, reviewed by looking at the rendered logo and icons",
  },
  {
    file: "src/assets/Fadogen.icon/icon.json",
    because: "written by Icon Composer, reviewed by opening the document there",
  },
];

const config: { include?: string[]; exclude?: string[]; rules: Rule[] } =
  await Bun.file(RULE_FILE).json();
const rules: Rule[] = config.rules;

/** Tracked files OCR would actually resolve a rule for. `exclude` has the
 *  highest precedence, then `include` keeps a file outright. An absent
 *  `include` is refused rather than approximated: see below. */
function trackedFiles(): string[] {
  // `-z` and NUL splitting, not lines: without it git C-quotes any path with
  // a non-ASCII byte, a tab or a newline, and the quoted form is what would
  // reach readFileSync and the glob matcher. The read then fails and no rule
  // matches the mangled name, so the guard would reject a perfectly valid
  // pull request over a filename it never actually looked at.
  const out = Bun.spawnSync(["git", "ls-files", "-z"]);
  return new TextDecoder().decode(out.stdout).split("\0").filter(Boolean);
}

function reviewableFiles(): string[] {
  return trackedFiles().filter((f) => {
    // OCR drops binaries at its first gate, before any rule is resolved, so a
    // rule must never look alive because it wins on a PNG.
    if (isBinary(f)) return false;
    if ((config.exclude ?? []).some((p) => matches(p, f))) return false;
    // With no `include`, OCR falls back to its extension allowlist and its
    // built-in test-file patterns, which this test does not model. Keeping
    // everything would not be merely stricter: a rule matching only files OCR
    // discards would pass the liveness check while never running. Fail loudly
    // instead of guessing.
    if ((config.include ?? []).length === 0) {
      throw new Error(
        "rule.json has no `include`: this validator cannot model OCR's extension allowlist. " +
          "Add an `include`, or teach the validator those gates.",
      );
    }
    return (config.include ?? []).some((p) => matches(p, f));
  });
}

/** Bun.Glob mishandles `**` inside a brace alternative: `{a/**,b}` does not
 *  match `a/y/z`, while doublestar (which OCR uses) does. Expand braces here
 *  and match each alternative on its own, or every brace rule with a `**`
 *  inside would look narrower than it is. */
function expandBraces(pattern: string): string[] {
  const open = pattern.indexOf("{");
  if (open === -1) return [pattern];
  let depth = 0;
  let close = -1;
  for (let i = open; i < pattern.length; i++) {
    if (pattern[i] === "{") depth++;
    else if (pattern[i] === "}" && --depth === 0) {
      close = i;
      break;
    }
  }
  if (close === -1) return [pattern];

  const parts: string[] = [];
  let level = 0;
  let start = open + 1;
  for (let i = open + 1; i < close; i++) {
    if (pattern[i] === "{") level++;
    else if (pattern[i] === "}") level--;
    else if (pattern[i] === "," && level === 0) {
      parts.push(pattern.slice(start, i));
      start = i + 1;
    }
  }
  parts.push(pattern.slice(start, close));

  return parts.flatMap((p) => expandBraces(pattern.slice(0, open) + p + pattern.slice(close + 1)));
}

/** OCR lowercases the path before matching; mirror that here. */
function matches(pattern: string, file: string): boolean {
  return expandBraces(pattern.toLowerCase()).some((p) => new Bun.Glob(p).match(file.toLowerCase()));
}

/** The self-sufficiency preamble is bookkeeping, not an invariant to carry. */
function blocksOf(rule: Rule): string[] {
  return rule.rule
    .replace(/^\[This rule intentionally[^\]]*\]\s*/, "")
    .split("\n\n")
    .map((b) => b.trim())
    .filter(Boolean);
}

function normalize(text: string): string {
  return text.replace(/\s+/g, " ").trim();
}

/** Short form for the failure message only. Never used to decide. */
function signature(block: string): string {
  return normalize(block).slice(0, 60);
}

function isExempt(rulePath: string, block: string): boolean {
  return EXEMPTIONS.some((e) => e.rule === rulePath && normalize(e.block) === normalize(block));
}

describe("rule.json coverage", () => {
  const files = reviewableFiles();

  test("the parsed configuration really has the shape the checks assume", () => {
    // The JSON is cast to a TypeScript type, which asserts nothing at runtime.
    // A hand-edited `"merge_system_rule": "false"` is a truthy STRING: every
    // check below would read it as enabled while OCR's boolean decoder rejects
    // the file or never applies the intended setting.
    const isStringArray = (v: unknown) => Array.isArray(v) && v.every((x) => typeof x === "string");
    const wrong: string[] = [];
    if (!isStringArray(config.include)) wrong.push("include must be an array of strings");
    if (config.exclude !== undefined && !isStringArray(config.exclude)) {
      wrong.push("exclude must be an array of strings");
    }
    if (!Array.isArray(config.rules)) wrong.push("rules must be an array");
    for (const [i, r] of (config.rules ?? []).entries()) {
      if (typeof r?.path !== "string") wrong.push(`rules[${i}].path must be a string`);
      if (typeof r?.rule !== "string") wrong.push(`rules[${i}].rule must be a string`);
      if (r?.merge_system_rule !== undefined && typeof r.merge_system_rule !== "boolean") {
        wrong.push(
          `rules[${i}].merge_system_rule must be a boolean, got ${typeof r.merge_system_rule}`,
        );
      }
    }
    expect(wrong).toEqual([]);
  });

  test("the repository has reviewable files to resolve against", () => {
    expect(files.length).toBeGreaterThan(100);
  });

  test("a winning rule carries every block of the rules it shadows", () => {
    const failures: string[] = [];

    for (const file of files) {
      const hit = rules.map((r, i) => ({ r, i })).filter(({ r }) => matches(r.path, file));
      if (hit.length < 2) continue;

      const winner = hit[0].r;
      const winnerBlocks = new Set(blocksOf(winner).map(normalize));

      for (const { r: shadowed } of hit.slice(1)) {
        for (const block of blocksOf(shadowed)) {
          if (isExempt(winner.path, block)) continue;
          // The block must appear as a block of its own, normalized and
          // EQUAL. A substring test would accept a winner that repeats the
          // paragraph and appends "this does not apply here", neutralizing the
          // invariant while looking like it carries it. Whatever a narrower
          // rule wants to add goes in a separate block, or in EXEMPTIONS with
          // its reason.
          if (winnerBlocks.has(normalize(block))) continue;
          failures.push(
            `${file}\n  wins:     ${winner.path}\n  shadows:  ${shadowed.path}\n  missing:  ${signature(block)}…`,
          );
        }
      }
    }

    // One line per (winner, shadowed, block), not per file, or a single gap in
    // a broad rule reports hundreds of times.
    const unique = [...new Set(failures.map((f) => f.split("\n").slice(1).join("\n")))];
    expect(unique).toEqual([]);
  });

  test("every rule merges the system rule unless exempted", () => {
    // Not "every code rule": a hard-coded extension list only models the
    // languages someone thought of, so a standalone rule for a language absent
    // from it could drop OCR's built-in review with the suite still green.
    // Merging is the default and costs nothing where OCR has no language rule;
    // every exception is declared with its reason instead.
    const missing = rules
      .filter((r) => !r.merge_system_rule)
      .filter((r) => !SYSTEM_RULE_EXEMPTIONS.some((e) => e.rule === r.path && e.because.trim()))
      .map((r) => r.path);
    const stale = SYSTEM_RULE_EXEMPTIONS.filter(
      (e) => !rules.some((r) => r.path === e.rule && !r.merge_system_rule),
    ).map((e) => e.rule);
    expect({ missing, stale }).toEqual({ missing: [], stale: [] });
  });

  test("a winning rule keeps the system rule the rules it shadows would merge", () => {
    // Copying every text block is not enough: flipping merge_system_rule to
    // false drops OCR's built-in language review for those files, silently.
    const failures = new Set<string>();

    for (const file of files) {
      const hit = rules.filter((r) => matches(r.path, file));
      if (hit.length < 2) continue;
      const winner = hit[0];
      if (winner.merge_system_rule) continue;

      for (const shadowed of hit.slice(1)) {
        if (!shadowed.merge_system_rule) continue;
        if (SYSTEM_RULE_EXEMPTIONS.some((e) => e.rule === winner.path)) continue;
        failures.add(`${winner.path} shadows ${shadowed.path} and drops the system rule`);
      }
    }

    expect([...failures]).toEqual([]);
  });

  test("every exclusion is declared with a reason", () => {
    const undeclared = (config.exclude ?? []).filter(
      (p) => !EXCLUSION_REASONS.some((e) => e.pattern === p && e.because.trim()),
    );
    const stale = EXCLUSION_REASONS.filter((e) => !(config.exclude ?? []).includes(e.pattern)).map(
      (e) => e.pattern,
    );
    expect({ undeclared, stale }).toEqual({ undeclared: [], stale: [] });
  });

  test("every rule carries actual guidance, not an empty body", () => {
    // Coverage is measured by pattern match alone, so a rule emptied by
    // accident still counts as reaching its files: clearing the standalone
    // `vite.config.ts` body would strip every repository-specific instruction
    // for that file while all the assertions here stay green. Blocks are
    // counted after the shared preamble is stripped, so a rule reduced to
    // that preamble is empty too.
    const hollow = rules
      .filter((r) => !r.rule.trim() || blocksOf(r).length === 0)
      .map((r) => r.path);
    expect(hollow).toEqual([]);
  });

  test("no tracked file is silently omitted by `include`", () => {
    // `exclude` justifies itself just above. Without the symmetric check,
    // narrowing `include` would drop whole layers before every assertion in
    // this file and leave the suite green: set it to `src/**/*` and the Rust
    // backend stops being reviewed while more than a hundred files still
    // satisfy every check here. For OCR the two omissions are one event, the
    // file is not reviewed, so both are declared in the same place.
    const omitted = trackedFiles()
      .filter((f) => !isBinary(f))
      .filter((f) => !(config.include ?? []).some((p) => matches(p, f)))
      .filter((f) => !EXCLUSION_REASONS.some((e) => matches(e.pattern, f)))
      .filter((f) => !UNCOVERED_EXEMPTIONS.some((e) => e.file === f));
    expect(omitted).toEqual([]);
  });

  test("every reviewable file is reached by a project rule", () => {
    // The inverse of the dead-rule check. Without it a newly tracked format
    // silently escapes the repository-wide conventions.
    const uncovered = files
      .filter((f) => !isBinary(f))
      .filter((f) => !rules.some((r) => matches(r.path, f)))
      .filter((f) => !UNCOVERED_EXEMPTIONS.some((e) => e.file === f));
    expect(uncovered).toEqual([]);
  });

  test("no brace alternative is duplicated", () => {
    // `{a.rs,a.rs}` passes the liveness check below twice on the same file,
    // so a sibling replaced by a copy of its neighbour looks alive while the
    // path it was meant to cover quietly falls back to a generic rule. The
    // uncovered and dead-rule checks stay green too, both files still having
    // some rule.
    const dupes = rules.flatMap((r) => {
      // Case-folded, like `matches` and the resolver: `{a.rs,A.rs}` is one
      // alternative written twice, and both would claim the same witness.
      const seen = new Set<string>();
      return expandBraces(r.path)
        .map((a) => a.toLowerCase())
        .filter((a) => (seen.has(a) ? true : (seen.add(a), false)))
        .map((a) => `${r.path} repeats ${a}`);
    });
    expect(dupes).toEqual([]);
  });

  test("each brace alternative wins on a file its siblings do not match", () => {
    // Liveness alone is not enough: `{src/foo.rs,src/*.rs}` lets both branches
    // succeed on the same witness, so a branch accidentally rewritten to
    // overlap its neighbour looks alive while the path it was meant to cover
    // falls back to a generic rule.
    const failures: string[] = [];
    for (const [index, rule] of rules.entries()) {
      const alts = expandBraces(rule.path);
      if (alts.length < 2) continue;
      for (const alt of alts) {
        const siblings = alts.filter((a) => a !== alt);
        const own = files.some(
          (f) =>
            matches(alt, f) &&
            !siblings.some((s) => matches(s, f)) &&
            rules.findIndex((r) => matches(r.path, f)) === index,
        );
        if (!own) failures.push(`${rule.path} :: ${alt} has no witness of its own`);
      }
    }
    expect(failures).toEqual([]);
  });

  test("no brace alternative is dead: each one wins on at least one file", () => {
    // Treating a rule as live when a single branch wins hides a misspelled or
    // superseded alternative: its files fall back to the generic rule while
    // the suite stays green.
    const dead: string[] = [];
    for (const rule of rules) {
      for (const alt of expandBraces(rule.path)) {
        const wins = files.some(
          (f) =>
            new Bun.Glob(alt.toLowerCase()).match(f.toLowerCase()) &&
            rules.find((r) => matches(r.path, f)) === rule,
        );
        if (!wins) dead.push(`${rule.path}  →  ${alt}`);
      }
    }
    expect(dead).toEqual([]);
  });

  test("no rule is dead: every rule wins on at least one tracked file", () => {
    const dead = rules
      .filter(
        (r) =>
          !files.some((f) => matches(r.path, f) && rules.find((x) => matches(x.path, f)) === r),
      )
      .map((r) => r.path);
    expect(dead).toEqual([]);
  });

  test("every exemption suppresses a block that is really shadowed", () => {
    // Naming a live rule is not enough: the block must actually be one this
    // rule shadows somewhere, or the exemption is dead weight that will later
    // silence an unrelated block sharing its prefix.
    const useless: string[] = [];

    for (const e of EXEMPTIONS) {
      if (!e.because.trim()) {
        useless.push(`${e.rule} / ${signature(e.block)}: empty reason`);
        continue;
      }
      const suppresses = files.some((f) => {
        const hit = rules.filter((r) => matches(r.path, f));
        if (hit.length < 2 || hit[0].path !== e.rule) return false;
        return hit
          .slice(1)
          .some((sh) => blocksOf(sh).some((b) => normalize(b) === normalize(e.block)));
      });
      if (!suppresses) useless.push(`${e.rule} / ${signature(e.block)}: shadows no such block`);
    }

    for (const e of SYSTEM_RULE_EXEMPTIONS) {
      if (!e.because.trim()) useless.push(`${e.rule}: empty reason`);
      const rule = rules.find((r) => r.path === e.rule);
      if (!rule) useless.push(`${e.rule}: names no rule`);
      else if (rule.merge_system_rule)
        useless.push(`${e.rule}: rule already merges, exemption idle`);
    }

    for (const e of UNCOVERED_EXEMPTIONS) {
      if (!e.because.trim()) useless.push(`${e.file}: empty reason`);
      if (!files.includes(e.file)) useless.push(`${e.file}: no longer a reviewable file`);
      else if (rules.some((r) => matches(r.path, e.file)))
        useless.push(`${e.file}: now covered by a rule, exemption idle`);
    }

    expect(useless).toEqual([]);
  });
});
