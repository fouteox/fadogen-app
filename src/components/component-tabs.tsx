import { useRef } from "react";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import {
  VP_COMPONENT_LABELS,
  VP_PAGE_COMPONENTS,
  type VpCatalog,
  type VpPageComponent,
} from "@/lib/vp-catalog";
interface ComponentTabsProps {
  catalog: VpCatalog;
  selected: VpPageComponent;
  onSelect: (component: VpPageComponent) => void;
}

/** One tab per component the page manages, with the count of installed versions. */
export function ComponentTabs({ catalog, selected, onSelect }: ComponentTabsProps) {
  const tabs = useRef<Array<HTMLButtonElement | null>>([]);
  const { t } = useTranslation();

  return (
    <div role="tablist" aria-label={t("Component")} className="flex flex-wrap gap-1 px-1">
      {VP_PAGE_COMPONENTS.map((component, index) => {
        const installedCount = catalog[component].filter((row) => row.isInstalled).length;
        const isSelected = component === selected;
        return (
          <button
            key={component}
            type="button"
            role="tab"
            id={`vp-tab-${component}`}
            aria-selected={isSelected}
            aria-controls="vp-panel"
            ref={(button) => {
              tabs.current[index] = button;
            }}
            tabIndex={isSelected ? 0 : -1}
            onKeyDown={(event) => {
              const count = VP_PAGE_COMPONENTS.length;
              let next: number;
              switch (event.key) {
                case "ArrowLeft":
                  next = (index + count - 1) % count;
                  break;
                case "ArrowRight":
                  next = (index + 1) % count;
                  break;
                case "Home":
                  next = 0;
                  break;
                case "End":
                  next = count - 1;
                  break;
                default:
                  return;
              }
              event.preventDefault();
              onSelect(VP_PAGE_COMPONENTS[next]);
              tabs.current[next]?.focus();
            }}
            onClick={() => onSelect(component)}
            className={cn(
              "flex items-center gap-1.5 rounded-md py-1.5 pr-2.5 pl-3 text-sm",
              isSelected
                ? "bg-muted text-foreground"
                : "text-muted-foreground hover:bg-muted/50 hover:text-foreground",
            )}
          >
            {VP_COMPONENT_LABELS[component]}
            <span
              aria-hidden={installedCount === 0}
              className={cn(
                "min-w-5 rounded-full px-1.5 text-center tabular-nums",
                installedCount === 0 && "invisible",
                isSelected ? "bg-background" : "bg-muted",
              )}
            >
              {installedCount}
            </span>
          </button>
        );
      })}
    </div>
  );
}
