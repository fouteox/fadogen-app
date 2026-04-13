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
    <label
      className={cn(
        "relative flex flex-col gap-1 rounded-lg border p-3 transition-all duration-150",
        "has-focus-visible:ring-2 has-focus-visible:ring-ring/50",
        disabled ? "cursor-not-allowed opacity-50" : "cursor-pointer",
        disabled
          ? "border-border bg-muted"
          : selected
            ? "border-info/40 bg-info/8"
            : "border-border bg-card hover:bg-accent/50 [&:has([data-doc-link]:hover)]:bg-card",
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
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          {icon && <span className="flex size-5 shrink-0 items-center justify-center">{icon}</span>}
          <span className="text-sm font-medium">{label}</span>
        </div>
        {docUrl && <ExternalDocLink url={docUrl} />}
      </div>
      {sublabel && <div>{sublabel}</div>}
      {description && <p className="text-muted-foreground text-xs leading-snug">{description}</p>}
      {warning && !disabled && (
        <p className="text-amber-500 dark:text-amber-400 text-xs leading-snug">{warning}</p>
      )}
      {disabled && disabledReason && (
        <p className="text-muted-foreground text-xs leading-snug">{disabledReason}</p>
      )}
    </label>
  );
}

const GRID_COLUMNS: Record<2 | 3 | 4, string> = {
  2: "grid-cols-2",
  3: "grid-cols-3",
  4: "grid-cols-4",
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
    <fieldset>
      <legend className="mb-2 text-sm font-medium">{label}</legend>
      <div role="radiogroup" className={cn("grid auto-rows-[1fr] gap-2", GRID_COLUMNS[columns])}>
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
