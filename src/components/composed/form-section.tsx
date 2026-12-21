import { cn } from "@/lib/utils";

function FormSection({
  title,
  children,
  className,
}: {
  title: string;
  children: React.ReactNode;
  className?: string;
}): React.ReactElement {
  return (
    <fieldset className={cn("min-w-0 w-full", className)}>
      <legend className="mb-4 w-full border-b pb-2 text-sm font-semibold">{title}</legend>
      <div className="space-y-4">{children}</div>
    </fieldset>
  );
}

export { FormSection };
