import { AlertTriangle, X } from "lucide-react";
import { cn } from "@/lib/utils";

interface ErrorBannerProps {
  error: string | null | undefined;
  onDismiss?: () => void;
  className?: string;
}

export function ErrorBanner({ error, onDismiss, className }: ErrorBannerProps) {
  if (!error) return null;

  return (
    <div
      className={cn(
        "flex gap-2 rounded-md bg-destructive/10 p-3 text-sm text-destructive",
        onDismiss ? "items-center" : "items-start",
        className,
      )}
    >
      <AlertTriangle className={cn("size-4 shrink-0", !onDismiss && "mt-0.5")} />
      <span className="flex-1">{error}</span>
      {onDismiss && (
        <button onClick={onDismiss} className="shrink-0 text-destructive/70 hover:text-destructive">
          <X className="size-4" />
        </button>
      )}
    </div>
  );
}
