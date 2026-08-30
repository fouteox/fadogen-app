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

/** A block deliberately left out of a shadowing rule, with the reason why. */
const EXEMPTIONS: { rule: string; blockStartsWith: string; because: string }[] = [
  {
    rule: "{src-tauri/src/commands/provisioning.rs,src-tauri/src/commands/teams/member.rs,src-tauri/src/commands/servers.rs}",
    blockStartsWith: "Hexagonal domain layer",
    because:
      "commands/ is the Tauri bridge and imports Tauri by construction; the domain ban would flag every handler",
  },
  {
    rule: "docs/adr/**/*.md",
    blockStartsWith: "Documentation.",
    because:
      "the ADR rule states its own, narrower contract; the generic one asks to report wrong statements where the ADR rule asks for silence on a well-formed record",
  },
  {
    rule: "{CONTEXT.md,AGENTS.md,CLAUDE.md,docs/agents/**/*.md}",
    blockStartsWith: "Documentation.",
    because:
      "the instruction-file rule already carries the same factual-drift check in a stricter form",
  },
];

/** A rule that deliberately turns merge_system_rule off while shadowing a rule
 *  that has it on, with the reason why. */
const SYSTEM_RULE_EXEMPTIONS: { rule: string; because: string }[] = [];

const config: { include?: string[]; exclude?: string[]; rules: Rule[] } =
  await Bun.file(RULE_FILE).json();
const rules: Rule[] = config.rules;

/** Tracked files OCR would actually resolve a rule for. `exclude` has the
 *  highest precedence, then `include` keeps a file outright. Without an
 *  `include` the remaining gates are OCR's extension allowlist and its
 *  built-in test-file patterns, which this test does not model: it keeps
 *  everything, which can only make the checks below stricter, never laxer. */
function reviewableFiles(): string[] {
  const out = Bun.spawnSync(["git", "ls-files"]);
  const all = new TextDecoder().decode(out.stdout).split("\n").filter(Boolean);
  const excluded = (config.exclude ?? []).map((p) => new Bun.Glob(p.toLowerCase()));
  const included = (config.include ?? []).map((p) => new Bun.Glob(p.toLowerCase()));
  return all.filter((f) => {
    const lower = f.toLowerCase();
    if (excluded.some((g) => g.match(lower))) return false;
    if (included.length > 0) return included.some((g) => g.match(lower));
    return true;
  });
}

/** OCR lowercases the path before matching; mirror that here. */
function matches(pattern: string, file: string): boolean {
  return new Bun.Glob(pattern.toLowerCase()).match(file.toLowerCase());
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
  return EXEMPTIONS.some(
    (e) => e.rule === rulePath && block.replace(/\s+/g, " ").startsWith(e.blockStartsWith),
  );
}

describe("rule.json coverage", () => {
  const files = reviewableFiles();

  test("the repository has reviewable files to resolve against", () => {
    expect(files.length).toBeGreaterThan(100);
  });

  test("a winning rule carries every block of the rules it shadows", () => {
    const failures: string[] = [];

    for (const file of files) {
      const hit = rules.map((r, i) => ({ r, i })).filter(({ r }) => matches(r.path, file));
      if (hit.length < 2) continue;

      const winner = hit[0].r;
      const winnerText = normalize(winner.rule);

      for (const { r: shadowed } of hit.slice(1)) {
        for (const block of blocksOf(shadowed)) {
          if (isExempt(winner.path, block)) continue;
          // The COMPLETE block must appear, not just its opening sentence: a
          // rule may append to a block it repeats, but it must never carry a
          // stale version of one. Matching on an incipit would let an invariant
          // added at the end of a broad block go missing everywhere else.
          if (winnerText.includes(normalize(block))) continue;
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

  test("no rule is dead: every rule wins on at least one tracked file", () => {
    const dead = rules
      .filter(
        (r) =>
          !files.some((f) => matches(r.path, f) && rules.find((x) => matches(x.path, f)) === r),
      )
      .map((r) => r.path);
    expect(dead).toEqual([]);
  });

  test("every declared exemption still applies to a real rule", () => {
    const declared = [...EXEMPTIONS, ...SYSTEM_RULE_EXEMPTIONS];
    const stale = declared.filter((e) => !rules.some((r) => r.path === e.rule)).map((e) => e.rule);
    expect(stale).toEqual([]);
  });
});
