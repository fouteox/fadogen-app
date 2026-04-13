import { Check } from "lucide-react";
import { cn } from "@/lib/utils";
import { ExternalDocLink } from "@/components/composed/external-doc-link";

function FeatureCard({
  label,
  description,
  warning,
  docUrl,
  checked,
  onCheckedChange,
}: {
  label: string;
  description?: string;
  warning?: string;
  docUrl?: string;
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
}): React.ReactElement {
  return (
    <div
      role="checkbox"
      aria-checked={checked}
      tabIndex={0}
      onClick={() => onCheckedChange(!checked)}
      onKeyDown={(e) => {
        if (e.key === " " || e.key === "Enter") {
          e.preventDefault();
          onCheckedChange(!checked);
        }
      }}
      className={cn(
        "flex cursor-pointer gap-3 rounded-lg border p-3 transition-all duration-150",
        checked
          ? "border-info/40 bg-info/8"
          : "border-border bg-card hover:bg-accent/50 [&:has([data-doc-link]:hover)]:bg-card",
      )}
    >
      <div
        className={cn(
          "flex size-4 shrink-0 items-center justify-center self-center rounded-full border transition-all duration-150",
          checked ? "border-info bg-info text-info-foreground" : "border-muted-foreground/40",
        )}
      >
        {checked && <Check className="size-3" strokeWidth={3} />}
      </div>
      <div className="flex min-w-0 flex-1 flex-col">
        <span className="text-sm font-medium">{label}</span>
        {description && (
          <span className="text-muted-foreground text-xs leading-snug">{description}</span>
        )}
        {warning && (
          <span className="text-amber-500 dark:text-amber-400 text-xs leading-snug">{warning}</span>
        )}
      </div>
      {docUrl && <ExternalDocLink url={docUrl} className="self-start" />}
    </div>
  );
}

export { FeatureCard };
