import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { useDetectProjectServer } from "@/hooks/queries/use-projects";
import { getErrorMessage } from "@/lib/utils";
import type { Project } from "@/types";

export function ProjectServerRow({ project }: { project: Pick<Project, "id" | "server"> }) {
  const { t } = useTranslation();
  const detect = useDetectProjectServer();
  const names = {
    php: "PHP",
    "laravel-rust": "Laravel Rust",
    "laravel-go": "Laravel Go",
    custom: t("Custom"),
  } satisfies Record<Project["server"], string>;

  return (
    <div className="flex items-center justify-between py-3.5">
      <div>
        <p className="text-xs text-muted-foreground">{t("Server")}</p>
        <p className="mt-0.5 text-sm">{names[project.server]}</p>
      </div>
      <Button
        variant="outline"
        size="sm"
        disabled={detect.isPending}
        onClick={() =>
          detect.mutate(project.id, {
            onError: (error) =>
              toast.error(getErrorMessage(error, t("An error occurred. Please try again."))),
          })
        }
      >
        {t("Detect again")}
      </Button>
    </div>
  );
}
