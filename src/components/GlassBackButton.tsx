import { ChevronLeft } from "lucide-react";

interface GlassBackButtonProps {
  onClick: () => void;
}

export function GlassBackButton({ onClick }: GlassBackButtonProps) {
  return (
    <button
      onClick={onClick}
      className="
        size-9 rounded-full flex items-center justify-center
        border border-white/10
        hover:bg-[rgba(255,255,255,0.15)]
        hover:backdrop-blur-lg
        hover:shadow-lg
        active:scale-95
        transition-transform active:duration-100
      "
    >
      <ChevronLeft className="size-6 text-white/90" />
    </button>
  );
}
