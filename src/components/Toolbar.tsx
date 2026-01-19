import { GlassBackButton } from "@/components/GlassBackButton";

interface ToolbarProps {
  title: string;
  onBack?: () => void;
  actions?: React.ReactNode;
}

export function Toolbar({ title, onBack, actions }: ToolbarProps) {
  return (
    <div
      data-tauri-drag-region
      className="flex h-12 shrink-0 items-center justify-between border-b pl-1 pr-4 pt-1"
    >
      <div className="flex items-center gap-2">
        {onBack && <GlassBackButton onClick={onBack} />}
        <h1 className="text-sm font-semibold">{title}</h1>
      </div>
      {actions && <div className="flex items-center gap-2">{actions}</div>}
    </div>
  );
}
