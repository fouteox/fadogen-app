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
      className="flex h-12 shrink-0 items-center px-2"
    >
      {/* Left: Back + Title */}
      <div className="flex items-center gap-2 flex-1">
        {(showBack || onBack) && (
          <GlassIconButton onClick={handleBack}>
            <ChevronLeft className="size-6 -ml-0.5" strokeWidth={1.5} />
          </GlassIconButton>
        )}
        <h1 className="text-sm font-semibold">{title}</h1>
      </div>

      {/* Center */}
      {center && <div className="flex items-center">{center}</div>}

      {/* Right: Actions */}
      <div className="flex items-center gap-2 flex-1 justify-end">
        {actions}
      </div>
    </div>
  );
}
