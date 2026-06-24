import { openUrl } from "@tauri-apps/plugin-opener";
import { ExternalLink } from "lucide-react";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";

function ExternalDocLink({
  url,
  className,
}: {
  url: string;
  className?: string;
}): React.ReactElement {
  const { t } = useTranslation();
  return (
    <button
      type="button"
      data-doc-link
      aria-label={t("Open documentation")}
      onClick={(e) => {
        e.preventDefault();
        e.stopPropagation();
        openUrl(url);
      }}
      className={cn(
        "text-muted-foreground hover:text-foreground hover:bg-muted shrink-0 cursor-pointer rounded-sm p-1.5 transition-colors",
        className,
      )}
    >
      <ExternalLink className="size-3.5" />
    </button>
  );
}

export { ExternalDocLink };
