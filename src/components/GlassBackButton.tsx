import { ChevronLeft } from "lucide-react";

interface GlassBackButtonProps {
  onClick: () => void;
}

export function GlassBackButton({ onClick }: GlassBackButtonProps) {
  return (
    <button
      onClick={onClick}
      className="glass-back-button size-9 rounded-full flex items-center justify-center"
    >
      <ChevronLeft className="size-6 -ml-0.5" strokeWidth={1.5} />
    </button>
  );
}
