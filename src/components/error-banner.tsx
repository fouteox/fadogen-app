import { useTranslation } from "react-i18next";
import { AlertTriangle, X } from "lucide-react";
import { cn } from "@/lib/utils";

interface ErrorBannerProps {
  error: string | null | undefined;
  onDismiss?: () => void;
  className?: string;
}

export function ErrorBanner({ error, onDismiss, className }: ErrorBannerProps) {
  const { t } = useTranslation();
  if (!error) return null;

  return (
    <div
      role="alert"
      className={cn(
        "flex gap-2 rounded-md bg-destructive/10 p-3 text-sm text-destructive",
        onDismiss ? "items-center" : "items-start",
        className,
      )}
    >
      <AlertTriangle className={cn("size-4 shrink-0", !onDismiss && "mt-0.5")} />
      <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">{error}</span>
      {onDismiss && (
        <button
          type="button"
          aria-label={t("Close")}
          onClick={onDismiss}
          className="flex size-6 items-center justify-center shrink-0 text-destructive/70 hover:text-destructive"
        >
          <X className="size-4" />
        </button>
      )}
    </div>
  );
}
