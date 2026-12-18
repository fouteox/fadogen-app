import { useLayoutEffect, useRef, useState } from "react";
import { Tooltip, TooltipTrigger, TooltipContent } from "@/components/ui/tooltip";
import { useTranslation } from "react-i18next";
import { ChevronLeft } from "lucide-react";
import { useRouter } from "@tanstack/react-router";
import { GlassIconButton } from "@/components/glass-icon-button";

interface ToolbarProps {
  title: string;
  showBack?: boolean;
  onBack?: () => void;
  center?: React.ReactNode;
  actions?: React.ReactNode;
}

export function Toolbar({ title, showBack, onBack, center, actions }: ToolbarProps) {
  const { t } = useTranslation();
  const router = useRouter();

  const handleBack = () => {
    if (onBack) {
      onBack();
    } else {
      router.history.back();
    }
  };

  const back = (showBack || onBack) && (
    <GlassIconButton className="shrink-0" title={t("Back")} onClick={handleBack}>
      <ChevronLeft className="size-5" strokeWidth={1.5} />
    </GlassIconButton>
  );

  if (center)
    return (
      <div className="@container shrink-0 border-b border-border/70">
        <div
          data-tauri-drag-region
          className="grid min-h-13 grid-cols-[minmax(0,1fr)_max-content_minmax(max-content,1fr)] items-center gap-2 px-4 py-1.5 @max-[45rem]:grid-cols-[minmax(0,1fr)_auto] @max-[24rem]:grid-cols-1"
        >
          <div className="flex min-w-0 items-center gap-2">
            {back}
            <ProjectTitle title={title} />
          </div>
          <div className="flex justify-center @max-[45rem]:col-span-full @max-[45rem]:row-start-2">
            {center}
          </div>
          <div className="flex justify-end gap-2 @max-[24rem]:justify-center @max-[24rem]:[&>div]:max-w-full @max-[24rem]:[&>div]:flex-wrap">
            {actions}
          </div>
        </div>
      </div>
    );

  return (
    <div
      data-tauri-drag-region
      className="flex h-13 shrink-0 items-center gap-2 border-b border-border/70 px-4"
    >
      <div className="flex items-center gap-2 flex-1 min-w-0">
        {back}
        <h1 title={title} className="truncate text-base font-semibold tracking-tight">
          {title}
        </h1>
      </div>
      <div className="flex items-center gap-2 flex-1 justify-end">{actions}</div>
    </div>
  );
}

function ProjectTitle({ title }: { title: string }) {
  const heading = useRef<HTMLHeadingElement>(null);
  const [clipped, setClipped] = useState(false);
  useLayoutEffect(() => {
    const node = heading.current!;
    const measure = () => setClipped(node.scrollWidth > node.clientWidth);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(node);
    return () => observer.disconnect();
  }, [title]);
  return (
    <Tooltip disabled={!clipped}>
      <TooltipTrigger
        render={
          <h1
            ref={heading}
            title={title}
            tabIndex={clipped ? 0 : undefined}
            className="truncate-start rounded-sm text-base font-semibold tracking-tight focus-visible:outline-2"
          >
            {title}
          </h1>
        }
      />
      <TooltipContent side="bottom" className="wrap-anywhere">
        {title}
      </TooltipContent>
    </Tooltip>
  );
}
