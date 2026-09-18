import type { UnitTone } from "@/lib/units";
import { cn } from "@/lib/utils";

/**
 * The dot every status card and Unit row carries. The tone is the caller's
 * reading of the thing observed — running, failed, or off — and it travels
 * as `data-tone` so what a panel means is readable without going through
 * the classes that paint it.
 */
export function StatusIndicator({ tone, className }: { tone: UnitTone; className?: string }) {
  return (
    <span
      data-tone={tone}
      className={cn(
        "size-2.5 rounded-full",
        tone === "failed"
          ? "bg-destructive"
          : tone === "active"
            ? "bg-success animate-pulse-indicator"
            : "bg-muted-foreground/50",
        className,
      )}
    />
  );
}
