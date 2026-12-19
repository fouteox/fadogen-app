import { useLayoutEffect, type ComponentProps, type Ref } from "react";
import { useTranslation } from "react-i18next";
import {
  Circle,
  CircleCheck,
  Monitor,
  CircleAlert,
  CircleX,
  PauseCircle,
  LoaderCircle,
  Copy,
  Check,
  Globe,
  Link2,
  CircleHelp,
} from "lucide-react";
import { toast } from "sonner";
import { DialogTrigger } from "@/components/ui/dialog";
import { isLinux } from "@/lib/platform";
import { Button } from "@/components/ui/button";
import { useCopyToClipboard } from "@/hooks/use-copy-to-clipboard";
import type { ProcessState } from "@/lib/project-workspace";
import { cn } from "@/lib/utils";

// WebKitGTK exposes a dialog trigger with aria-haspopup as a combo box to
// AT-SPI. Keep the native button, expanded state and dialog association.
export function WorkspaceDialogTrigger(props: ComponentProps<typeof DialogTrigger>) {
  return <DialogTrigger {...props} aria-haspopup={isLinux() ? undefined : "dialog"} />;
}

export type IndicatorState =
  | ProcessState
  | "served"
  | "linked"
  | "shared"
  | "unknown"
  | "unlinked"
  | "removing";
export function StateIcon({ state }: { state: IndicatorState }) {
  const { t } = useTranslation();
  const icons = {
    served: [Monitor, t("Served by PHP-FPM"), "text-muted-foreground"],
    running: [CircleCheck, t("Running"), "text-success"],
    stopped: [Circle, t("Stopped"), "text-muted-foreground"],
    paused: [PauseCircle, t("Paused while sharing"), "text-warning"],
    exited: [CircleX, t("Failed"), "text-destructive"],
    preparing: [LoaderCircle, t("Getting ready"), "text-info motion-safe:animate-spin"],
    compiling: [LoaderCircle, t("Compiling"), "text-info motion-safe:animate-spin"],
    starting: [LoaderCircle, t("Starting"), "text-info motion-safe:animate-spin"],
    removing: [CircleAlert, t("Removal pending"), "text-warning"],
    linked: [Link2, t("Linked"), "text-info"],
    shared: [Globe, t("Link active"), "text-violet-700 dark:text-violet-300"],
    unlinked: [Circle, t("Server not linked"), "text-muted-foreground"],
    unknown: [CircleHelp, t("Unknown"), "text-muted-foreground"],
  } as const;
  const [Icon, label, color] = icons[state];
  return (
    <>
      <Icon aria-hidden className={cn("size-3.5 shrink-0", color)} />
      <span className="sr-only">{label}</span>
    </>
  );
}
export function CopyButton({
  ref,
  text,
  label,
  showLabel = false,
}: {
  ref?: Ref<HTMLButtonElement>;
  text: string;
  label: string;
  showLabel?: boolean;
}) {
  const { t } = useTranslation();
  const { copy, hasCopied, reset } = useCopyToClipboard();
  useLayoutEffect(reset, [reset, text]);
  const Icon = hasCopied ? Check : Copy;
  return (
    <>
      <Button
        ref={ref}
        variant="ghost"
        size={showLabel ? "sm" : "icon-sm"}
        title={label}
        aria-label={label}
        disabled={!text}
        className="text-[13px]"
        onClick={async () => {
          if (!(await copy(text))) toast.error(t("Could not copy to the clipboard."));
        }}
      >
        <Icon className="size-3.5" />
        {showLabel && label}
      </Button>
      <span role="status" className="sr-only">
        {hasCopied && t("Copied!")}
      </span>
    </>
  );
}
