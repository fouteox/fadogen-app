import { ChevronLeft } from "lucide-react";
import { GlassIconButton } from "@/components/GlassIconButton";

interface ToolbarProps {
  title: string;
  onBack?: () => void;
  actions?: React.ReactNode;
}

export function Toolbar({ title, onBack, actions }: ToolbarProps) {
  return (
    <div
      data-tauri-drag-region
      className="flex h-12 shrink-0 items-center justify-between border-b px-4 pt-1"
    >
      <div className="flex items-center gap-2">
        {onBack && (
          <GlassIconButton onClick={onBack}>
            <ChevronLeft className="size-6 -ml-0.5" strokeWidth={1.5} />
          </GlassIconButton>
        )}
        <h1 className="text-sm font-semibold">{title}</h1>
      </div>
      {actions && <div className="flex items-center gap-2">{actions}</div>}
    </div>
  );
}
