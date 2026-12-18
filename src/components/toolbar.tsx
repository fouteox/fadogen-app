import { useTranslation } from "react-i18next";
import { ChevronLeft } from "lucide-react";
import { useRouter } from "@tanstack/react-router";
import { GlassIconButton } from "@/components/glass-icon-button";

interface ToolbarProps {
  title: string;
  showBack?: boolean;
  onBack?: () => void;
  center?: React.ReactNode;
  actions?: React.ReactNode;
}

export function Toolbar({ title, showBack, onBack, center, actions }: ToolbarProps) {
  const { t } = useTranslation();
  const router = useRouter();

  const handleBack = () => {
    if (onBack) {
      onBack();
    } else {
      router.history.back();
    }
  };

  return (
    <div
      data-tauri-drag-region
      className="flex h-13 shrink-0 items-center gap-2 border-b border-border/70 px-4"
    >
      {/* Left: Back + Title */}
      <div className="flex items-center gap-2 flex-1 min-w-0">
        {(showBack || onBack) && (
          <GlassIconButton className="shrink-0" title={t("Back")} onClick={handleBack}>
            <ChevronLeft className="size-5" strokeWidth={1.5} />
          </GlassIconButton>
        )}
        <h1 title={title} className="truncate text-base font-semibold tracking-tight">
          {title}
        </h1>
      </div>

      {/* Center */}
      {center && <div className="flex items-center">{center}</div>}

      {/* Right: Actions */}
      <div className="flex items-center gap-2 flex-1 justify-end">{actions}</div>
    </div>
  );
}
