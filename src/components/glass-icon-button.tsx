import { cn } from "@/lib/utils";

interface GlassIconButtonProps {
  onClick?: () => void;
  children: React.ReactNode;
  title?: string;
  className?: string;
  disabled?: boolean;
}

export function GlassIconButton({
  onClick,
  children,
  title,
  className,
  disabled,
}: GlassIconButtonProps) {
  return (
    <button
      type="button"
      onClick={onClick}
      title={title}
      aria-label={title}
      disabled={disabled}
      className={cn(
        "glass-icon-button size-9 rounded-full flex items-center justify-center",
        disabled && "pointer-events-none opacity-50",
        className,
      )}
    >
      {children}
    </button>
  );
}
