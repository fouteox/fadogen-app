import { useTranslation } from "react-i18next";
import { AlertTriangle } from "lucide-react";

export function DockerModeWarning({ name }: { name: string }) {
  const { t } = useTranslation();
  return (
    <div className="flex items-start gap-2 rounded-md bg-muted p-3 text-sm text-muted-foreground">
      <AlertTriangle className="size-4 shrink-0 mt-0.5" />
      <span>
        {t(
          "{{name}} is not available in Docker mode. Each project manages its own services via docker.",
          { name },
        )}
      </span>
    </div>
  );
}
