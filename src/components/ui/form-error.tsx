import { cn } from "@/lib/utils";

export function FormError({
  message,
  className,
}: {
  message: string | null | undefined;
  className?: string;
}) {
  if (!message) return null;
  return (
    <p role="alert" className={cn("text-sm text-destructive [overflow-wrap:anywhere]", className)}>
      {message}
    </p>
  );
}
