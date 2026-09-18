import { cn } from "@/lib/utils";

/**
 * The dot every status card and Unit row carries: running, stopped, or in
 * error. `hasError` is what the caller decides — a Unit stopped on purpose
 * is not an error, one that was meant to run is.
 */
export function StatusIndicator({ status, hasError }: { status: string; hasError?: boolean }) {
  return (
    <span
      className={cn(
        "size-2.5 rounded-full",
        hasError
          ? "bg-destructive"
          : status === "running"
            ? "bg-success animate-pulse-indicator"
            : "bg-muted-foreground/50",
      )}
    />
  );
}
