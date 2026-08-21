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
      className={cn(
        "flex gap-3 rounded-lg border p-3 transition-all duration-150",
        "has-[:focus-visible]:ring-2 has-[:focus-visible]:ring-ring",
        checked
          ? "border-info/40 bg-info/8"
          : "border-border bg-card hover:bg-accent/50 [&:has([data-doc-link]:hover)]:bg-card",
      )}
    >
      {/* A real checkbox wrapped in a label keeps the whole card keyboard- and
          screen-reader-accessible without an interactive role on a div; the doc
          link stays a sibling so it is never nested inside the checkbox. */}
      <label className="flex min-w-0 flex-1 cursor-pointer gap-3">
        <input
          type="checkbox"
          checked={checked}
          onChange={(e) => onCheckedChange(e.target.checked)}
          className="sr-only"
        />
        <div
          aria-hidden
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
            <span className="text-amber-500 dark:text-amber-400 text-xs leading-snug">
              {warning}
            </span>
          )}
        </div>
      </label>
      {docUrl && <ExternalDocLink url={docUrl} className="self-start" />}
    </div>
  );
}

export { FeatureCard };
