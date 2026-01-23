import { ChevronLeft } from "lucide-react";
import { useRouter } from "@tanstack/react-router";
import { GlassIconButton } from "@/components/GlassIconButton";

interface ToolbarProps {
  title: string;
  showBack?: boolean;
  onBack?: () => void;
  actions?: React.ReactNode;
}

export function Toolbar({ title, showBack, onBack, actions }: ToolbarProps) {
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
      className="flex h-12 shrink-0 items-center justify-between px-4"
    >
      <div className="flex items-center gap-2">
        {(showBack || onBack) && (
          <GlassIconButton onClick={handleBack}>
            <ChevronLeft className="size-6 -ml-0.5" strokeWidth={1.5} />
          </GlassIconButton>
        )}
        <h1 className="text-sm font-semibold">{title}</h1>
      </div>
      {actions && <div className="flex items-center gap-2">{actions}</div>}
    </div>
  );
}
