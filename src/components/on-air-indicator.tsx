import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";

interface OnAirIndicatorProps {
  className?: string;
}

export function OnAirIndicator({ className }: OnAirIndicatorProps) {
  const { t } = useTranslation();
  const label = t("Shared publicly");
  return (
    <span
      role="img"
      aria-label={label}
      className={cn("size-2 rounded-full bg-success animate-pulse-indicator", className)}
      title={label}
    />
  );
}
