/**
 * Which resources a run of setup-binaries.ts sets up. Without arguments it
 * sets up every one; `--only caddy,mailpit,cloudflared` restricts it to the
 * named ones, which is how CI fetches the three Go programs whose license
 * notices it checks without downloading PHP or building the shim.
 */

/** Every resource, in the order a full run sets them up. */
export const SETUP_STEPS = [
  "caddy",
  "cacert",
  "mailpit",
  "cloudflared",
  "php",
  "composer",
  "fadogen-shim",
] as const;

export type SetupStep = (typeof SETUP_STEPS)[number];

function isSetupStep(name: string): name is SetupStep {
  return (SETUP_STEPS as readonly string[]).includes(name);
}

/**
 * Reads the command-line arguments, `--only a,b` or `--only=a,b`, and
 * returns the steps to run in their canonical order. Any other argument, an
 * unknown name or an empty list throws, so that a typo can never shrink a
 * release build to fewer resources than it ships.
 */
export function selectSteps(args: readonly string[]): SetupStep[] {
  let only: string | undefined;
  for (let i = 0; i < args.length; i++) {
    const arg = args[i];
    if (arg === undefined) continue;
    if (arg.startsWith("--only=")) {
      only = arg.slice("--only=".length);
    } else if (arg === "--only") {
      only = args[i + 1];
      if (only === undefined) throw new Error("--only needs a comma-separated list of resources");
      i++;
    } else {
      throw new Error(`unknown argument ${arg}`);
    }
  }
  if (only === undefined) return [...SETUP_STEPS];

  const names = only.split(",").map((name) => name.trim());
  if (names.length === 0 || names.some((name) => name === "")) {
    throw new Error(`--only names no resource: "${only}"`);
  }
  for (const name of names) {
    if (!isSetupStep(name)) {
      throw new Error(
        `--only: unknown resource ${name}, expected one of ${SETUP_STEPS.join(", ")}`,
      );
    }
  }
  return SETUP_STEPS.filter((step) => names.includes(step));
}
