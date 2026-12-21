import { useTranslation } from "react-i18next";
import { Play, Square } from "lucide-react";
import { Button } from "@/components/ui/button";

interface ServiceControlsProps {
  running: boolean;
  busy: boolean;
  onStart: () => void;
  onStop: () => void;
  children: React.ReactNode;
}

export function ServiceControls({
  running,
  busy,
  onStart,
  onStop,
  children,
}: ServiceControlsProps) {
  const { t } = useTranslation();
  const action = running ? t("Stop") : t("Start");
  const Icon = running ? Square : Play;

  return (
    <div className="flex shrink-0 flex-wrap items-center gap-3 border-b pb-4">
      <div className="flex flex-1 flex-wrap items-center gap-x-4 gap-y-2 text-sm">{children}</div>
      <Button
        className="ml-auto"
        size="sm"
        variant={running ? "outline" : "default"}
        onClick={running ? onStop : onStart}
        disabled={busy}
        title={action}
      >
        <Icon className="size-3.5" />
        {action}
      </Button>
    </div>
  );
}
