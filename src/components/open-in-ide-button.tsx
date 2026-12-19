import { useTranslation } from "react-i18next";
import { ChevronDown, Check } from "lucide-react";
import { Tooltip, TooltipTrigger, TooltipContent } from "@/components/ui/tooltip";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { useSettings, useUpdateSettings } from "@/hooks/queries/use-settings";
import { useInstalledIdes } from "@/hooks/queries/use-ide";
import { openInIde } from "@/lib/api";
import { toast } from "sonner";
import { getErrorMessage } from "@/lib/utils";
import { IdeIcon } from "./ide-icon";
import type { IdeInfo } from "@/types";

interface OpenInIdeButtonProps {
  projectPath: string;
}

export function OpenInIdeButton({ projectPath }: OpenInIdeButtonProps) {
  const { t } = useTranslation();
  const editors = useInstalledIdes();
  const { data: installedIdes = [] } = editors;
  const { data: settings } = useSettings();
  const updateSettings = useUpdateSettings({ networkMode: "always" });

  const preferredIde = settings?.preferredIde ?? null;
  const preferredInstalled = preferredIde
    ? installedIdes.find((ide) => ide.id === preferredIde)
    : null;

  const handleOpen = async (ide: IdeInfo) => {
    try {
      await openInIde(ide.id, projectPath);
      return true;
    } catch (error) {
      toast.error(getErrorMessage(error, t("Failed to open editor")));
      void editors.refetch();
      return false;
    }
  };

  const handleSelect = async (ide: IdeInfo) => {
    if (!(await handleOpen(ide))) return;
    if (preferredIde !== ide.id) {
      updateSettings.mutate(
        { preferredIde: ide.id },
        { onError: () => toast.error(t("Failed to save")) },
      );
    }
  };

  if (editors.isLoading || (editors.isFetching && !editors.isFetchedAfterMount))
    return <span role="status">{t("Loading...")}</span>;
  if (editors.isError)
    return (
      <Button variant="outline" size="sm" onClick={() => editors.refetch()}>
        {t("Retry")}
      </Button>
    );
  if (installedIdes.length === 0) {
    return <span className="text-sm text-muted-foreground">{t("No editor found")}</span>;
  }

  const label = preferredInstalled
    ? t("Open in {{editor}}", { editor: preferredInstalled.displayName })
    : undefined;

  // Keep the menu trigger mounted when the first successful choice adds a shortcut.
  return (
    <div className="flex min-w-0 items-center">
      {preferredInstalled && (
        <Tooltip>
          <TooltipTrigger
            render={
              <Button
                variant="outline"
                size="sm"
                aria-label={label}
                className="min-w-0 shrink rounded-r-none"
                onClick={() => handleOpen(preferredInstalled)}
              >
                <IdeIcon ide={preferredInstalled.id} />
                <span className="truncate">{preferredInstalled.displayName}</span>
              </Button>
            }
          />
          <TooltipContent className="wrap-anywhere">{label}</TooltipContent>
        </Tooltip>
      )}
      <DropdownMenu
        onOpenChange={(open) => {
          if (open) void editors.refetch({ cancelRefetch: false });
        }}
      >
        <DropdownMenuTrigger
          render={
            <Button
              aria-label={t("Open in Editor")}
              variant="outline"
              size="sm"
              className={preferredInstalled ? "rounded-l-none border-l-0 px-1.5" : undefined}
            >
              {!preferredInstalled && t("Open in Editor")}
              <ChevronDown className={preferredInstalled ? "size-3.5" : "ml-1 size-3.5"} />
            </Button>
          }
        />
        <DropdownMenuContent align="end" className="min-w-44">
          {editors.isFetching ? (
            <DropdownMenuItem disabled>{t("Loading...")}</DropdownMenuItem>
          ) : (
            installedIdes.map((ide) => (
              <DropdownMenuItem key={ide.id} onClick={() => handleSelect(ide)}>
                <IdeIcon ide={ide.id} />
                <span className="wrap-anywhere">{ide.displayName}</span>
                {ide.id === preferredIde && <Check aria-hidden className="ml-auto size-3.5" />}
              </DropdownMenuItem>
            ))
          )}
        </DropdownMenuContent>
      </DropdownMenu>
    </div>
  );
}
