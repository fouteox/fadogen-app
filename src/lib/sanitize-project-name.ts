export function sanitizeProjectName(input: string): string {
  return (
    input
      .toLowerCase()
      // Spaces and underscores → hyphens
      .replace(/[\s_]/g, "-")
      // Remove invalid characters (keep a-z, 0-9, -)
      .replace(/[^a-z0-9-]/g, "")
      // Collapse consecutive hyphens
      .replace(/-{2,}/g, "-")
      // Remove leading hyphens
      .replace(/^-+/, "")
  );
}
