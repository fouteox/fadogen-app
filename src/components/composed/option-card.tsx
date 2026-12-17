import { Check } from "lucide-react";
import { cn } from "@/lib/utils";
import { ExternalDocLink } from "@/components/composed/external-doc-link";

export type OptionCardOption = {
  value: string;
  label: string;
  description?: string;
  warning?: string;
  icon?: React.ReactNode;
  sublabel?: React.ReactNode;
  docUrl?: string;
  disabled?: boolean;
  disabledReason?: React.ReactNode;
};

function OptionCard({
  value,
  label,
  description,
  warning,
  icon,
  sublabel,
  docUrl,
  disabled,
  disabledReason,
  selected,
  onSelect,
  name,
}: OptionCardOption & {
  selected: boolean;
  onSelect: (value: string) => void;
  name: string;
}): React.ReactElement {
  return (
    <div
      className={cn(
        "relative flex min-w-0 rounded-lg border transition-colors duration-150",
        "has-focus-visible:ring-2 has-focus-visible:ring-foreground",
        disabled && "opacity-50",
        disabled
          ? "border-border bg-muted"
          : selected
            ? "border-info/40 bg-info/8"
            : "border-border bg-card hover:bg-accent/50 [&:has([data-doc-link]:hover)]:bg-card",
      )}
    >
      <label
        className={cn(
          "flex min-w-0 flex-1 flex-col gap-1 px-3 py-2",
          disabled ? "cursor-not-allowed" : "cursor-pointer",
          docUrl && "pr-9",
        )}
      >
        <input
          type="radio"
          className="sr-only"
          name={name}
          value={value}
          checked={selected && !disabled}
          disabled={disabled}
          onChange={() => !disabled && onSelect(value)}
        />
        <div className="flex items-center justify-between gap-1">
          <div className="flex min-w-0 items-center gap-2">
            {icon && (
              <span className="flex size-5 shrink-0 items-center justify-center">{icon}</span>
            )}
            <span className="text-sm font-medium [overflow-wrap:anywhere]">{label}</span>
          </div>
          {selected && !disabled && <Check aria-hidden className="size-3.5 shrink-0 text-info" />}
        </div>
        {sublabel && <div>{sublabel}</div>}
        {description && <p className="text-muted-foreground text-xs leading-snug">{description}</p>}
        {warning && !disabled && <p className="text-warning text-xs leading-snug">{warning}</p>}
        {disabled && disabledReason && (
          <p className="text-muted-foreground text-xs leading-snug">{disabledReason}</p>
        )}
      </label>
      {docUrl && (
        <ExternalDocLink label={label} url={docUrl} className="absolute right-1 top-1.5" />
      )}
    </div>
  );
}

const GRID_COLUMNS: Record<2 | 3 | 4, string> = {
  2: "grid-cols-1 @[22rem]:grid-cols-2",
  3: "grid-cols-1 @[22rem]:grid-cols-2 @[32rem]:grid-cols-3",
  4: "grid-cols-1 @[20rem]:grid-cols-2 @[39rem]:grid-cols-4",
};

function OptionCardGroup({
  label,
  columns = 2,
  children,
}: {
  label: string;
  columns?: 2 | 3 | 4;
  children: React.ReactNode;
}): React.ReactElement {
  return (
    <fieldset className="@container min-w-0">
      <legend className="mb-2 text-sm font-medium">{label}</legend>
      <div role="radiogroup" aria-label={label} className={cn("grid gap-2", GRID_COLUMNS[columns])}>
        {children}
      </div>
    </fieldset>
  );
}

function OptionCardGroupFromOptions({
  label,
  options,
  columns = 2,
  value,
  onChange,
  name,
}: {
  label: string;
  options: OptionCardOption[];
  columns?: 2 | 3 | 4;
  value: string;
  onChange: (value: string) => void;
  name: string;
}): React.ReactElement {
  return (
    <OptionCardGroup label={label} columns={columns}>
      {options.map((opt) => (
        <OptionCard
          key={opt.value}
          {...opt}
          selected={value === opt.value}
          onSelect={onChange}
          name={name}
        />
      ))}
    </OptionCardGroup>
  );
}

export { OptionCardGroupFromOptions };
