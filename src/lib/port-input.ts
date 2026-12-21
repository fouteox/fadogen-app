/** Preserve the typed value until it represents a complete TCP port. */
export function parsePort(input: string): number | null {
  if (!/^\d+$/.test(input)) return null;
  const port = Number(input);
  return port >= 1 && port <= 65535 ? port : null;
}
