import { useTranslation } from "react-i18next";
import { ChevronDown, Check } from "lucide-react";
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
import type { IdeInfo } from "@/types";

interface OpenInIdeButtonProps {
  projectPath: string;
}

export function OpenInIdeButton({ projectPath }: OpenInIdeButtonProps) {
  const { t } = useTranslation();
  const editors = useInstalledIdes();
  const { data: installedIdes = [] } = editors;
  const { data: settings } = useSettings();
  const updateSettings = useUpdateSettings();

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

  if (editors.isLoading) return <span role="status">{t("Loading...")}</span>;
  if (editors.isError && !installedIdes.length)
    return (
      <Button variant="outline" size="sm" onClick={() => editors.refetch()}>
        {t("Retry")}
      </Button>
    );
  if (installedIdes.length === 0) {
    return <span className="text-sm text-muted-foreground">{t("No editor found")}</span>;
  }

  if (preferredInstalled) {
    return (
      <div className="flex items-center">
        <Button
          variant="outline"
          size="sm"
          className="rounded-r-none"
          onClick={() => handleOpen(preferredInstalled)}
        >
          {t("Open in {{editor}}", { editor: preferredInstalled.displayName })}
        </Button>
        <DropdownMenu>
          <DropdownMenuTrigger
            render={
              <Button
                aria-label={t("Open in Editor")}
                variant="outline"
                size="sm"
                className="rounded-l-none border-l-0 px-1.5"
              >
                <ChevronDown className="size-3.5" />
              </Button>
            }
          />
          <DropdownMenuContent align="end">
            {installedIdes.map((ide) => (
              <DropdownMenuItem key={ide.id} onClick={() => handleSelect(ide)}>
                {ide.id === preferredIde && <Check className="size-3.5" />}
                {ide.displayName}
              </DropdownMenuItem>
            ))}
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
    );
  }

  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          <Button variant="outline" size="sm">
            {t("Open in Editor")}
            <ChevronDown className="size-3.5 ml-1" />
          </Button>
        }
      />
      <DropdownMenuContent align="end">
        {installedIdes.map((ide) => (
          <DropdownMenuItem key={ide.id} onClick={() => handleSelect(ide)}>
            {ide.displayName}
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
