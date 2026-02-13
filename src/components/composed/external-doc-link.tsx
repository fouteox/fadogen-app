import { openUrl } from "@tauri-apps/plugin-opener";
import { ExternalLink } from "lucide-react";
import { cn } from "@/lib/utils";

function ExternalDocLink({
  url,
  className,
}: {
  url: string;
  className?: string;
}): React.ReactElement {
  return (
    <div
      role="link"
      data-doc-link
      tabIndex={0}
      onClick={(e) => {
        e.preventDefault();
        e.stopPropagation();
        openUrl(url);
      }}
      onKeyDown={(e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          e.stopPropagation();
          openUrl(url);
        }
      }}
      className={cn(
        "text-muted-foreground hover:text-foreground hover:bg-muted shrink-0 cursor-pointer rounded-sm p-1.5 transition-colors",
        className,
      )}
    >
      <ExternalLink className="size-3.5" />
    </div>
  );
}

export { ExternalDocLink };
