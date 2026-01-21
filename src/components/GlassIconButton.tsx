import { cn } from "@/lib/utils";

interface GlassIconButtonProps {
  onClick: () => void;
  children: React.ReactNode;
  title?: string;
  className?: string;
}

export function GlassIconButton({
  onClick,
  children,
  title,
  className,
}: GlassIconButtonProps) {
  return (
    <button
      onClick={onClick}
      title={title}
      className={cn(
        "glass-icon-button size-9 rounded-full flex items-center justify-center",
        className
      )}
    >
      {children}
    </button>
  );
}
