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
    <fieldset
      className={cn(
        "rounded-lg border border-border bg-muted/15 px-4 pb-4 pt-3",
        className,
      )}
    >
      <legend className="px-2 text-xs font-medium uppercase text-muted-foreground">
        {title}
      </legend>
      <div className="space-y-5">{children}</div>
    </fieldset>
  );
}

export { FormSection };
