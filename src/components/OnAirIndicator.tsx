import { cn } from "@/lib/utils";

interface OnAirIndicatorProps {
  className?: string;
}

export function OnAirIndicator({ className }: OnAirIndicatorProps) {
  return (
    <span
      className={cn(
        "size-2 rounded-full bg-success animate-pulse-indicator",
        className
      )}
      title="Shared publicly"
    />
  );
}
