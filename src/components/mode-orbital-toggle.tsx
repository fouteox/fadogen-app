import { Server, Container } from "lucide-react";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import { Tooltip, TooltipTrigger, TooltipContent } from "@/components/ui/tooltip";

interface ModeOrbitalToggleProps {
  currentMode: "native" | "container";
  onSwitch: (mode: "native" | "container") => void;
  isDisabled?: boolean;
  isContainerUnavailable?: boolean;
  containerUnavailableReason?: string;
}

export function ModeOrbitalToggle({
  currentMode,
  onSwitch,
  isDisabled,
  isContainerUnavailable,
  containerUnavailableReason,
}: ModeOrbitalToggleProps) {
  const { t } = useTranslation();

  return (
    <div
      className={cn(
        "glass-toggle relative inline-flex h-9 items-center gap-1 rounded-full p-1",
        isDisabled && "pointer-events-none opacity-50",
      )}
    >
      {/* Native */}
      <button
        type="button"
        onClick={() => onSwitch("native")}
        disabled={isDisabled}
        className={cn(
          "glass-toggle-option relative z-10 flex h-full items-center gap-1.5 rounded-full px-3",
          "text-xs font-medium select-none",
          currentMode === "native" ? "glass-toggle-option--active" : "",
          "text-foreground",
          "disabled:cursor-not-allowed",
        )}
      >
        <Server className="size-3.5" />
        <span>{t("Native")}</span>
      </button>

      {/* Container */}
      <Tooltip>
        <TooltipTrigger render={<span className="flex h-full" />}>
          <button
            type="button"
            onClick={() => onSwitch("container")}
            disabled={isDisabled || isContainerUnavailable}
            className={cn(
              "glass-toggle-option relative z-10 flex h-full items-center gap-1.5 rounded-full px-3",
              "text-xs font-medium select-none",
              currentMode === "container" ? "glass-toggle-option--active" : "",
              "text-foreground",
              "disabled:cursor-not-allowed disabled:opacity-40",
            )}
          >
            <Container className="size-3.5" />
            <span>{t("Container")}</span>
          </button>
        </TooltipTrigger>
        {isContainerUnavailable && containerUnavailableReason && (
          <TooltipContent>{containerUnavailableReason}</TooltipContent>
        )}
      </Tooltip>
    </div>
  );
}
