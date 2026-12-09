import { useTranslation } from "react-i18next";
import { Loader2 } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { StatusIndicator } from "@/components/status-indicator";
import {
  useNativeOctaneState,
  useRestartNativeOctane,
  useSetProjectOctane,
} from "@/hooks/queries/use-projects";
import { nativeOctaneRow, octaneDescription, type NativeOctaneRow } from "@/lib/native-octane";
import { getErrorMessage } from "@/lib/utils";
import type { Project } from "@/types";

/**
 * The project's Laravel Octane opt-in, in either mode. In the Container
 * mode its pod runs `octane:start` (ADR 0014); in the Native mode Fadogen's
 * own FrankenPHP serves it on two loopback ports (ADR 0028), and this
 * section shows that server, how it exited when it did, and starts it
 * again on demand. Saves reload the workers in both modes (ADR 0018).
 */
export function ProjectOctaneSection({ project }: { project: Project }) {
  const { t } = useTranslation();
  const octaneMutation = useSetProjectOctane();
  const stateQuery = useNativeOctaneState(project.id, project.mode);
  const restart = useRestartNativeOctane();

  const state = stateQuery.data;
  const description = {
    pod: t("Runs the pod on octane:start; saves reload the workers"),
    native: t("Runs octane:start on Fadogen's FrankenPHP; saves reload the workers"),
    nativeUnsupported: t(
      "Octane runs in the Native mode on macOS and Linux only for now; the Container mode runs it here",
    ),
  }[octaneDescription(project.mode, state)];
  const row = nativeOctaneRow(project.mode, project.octane, state);

  const handleOctane = (checked: boolean) => {
    octaneMutation.mutate(
      { id: project.id, octane: checked },
      {
        onSuccess: () => toast.success(checked ? t("Octane enabled") : t("Octane disabled")),
        onError: (error) => toast.error(getErrorMessage(error, t("Failed to update Octane"))),
      },
    );
  };

  const handleRestart = () => {
    restart.mutate(project.id, {
      onError: (error) =>
        toast.error(getErrorMessage(error, t("The Octane server could not be started"))),
    });
  };

  return (
    <div>
      <h2 className="mb-1 text-xs font-medium uppercase tracking-wide text-muted-foreground">
        {t("Octane")}
      </h2>
      <div className="divide-y divide-border">
        <div className="flex items-center justify-between gap-3 py-3.5">
          <div className="min-w-0">
            <span className="text-sm">{t("Laravel Octane")}</span>
            <p className="text-xs text-muted-foreground">{description}</p>
          </div>
          <div className="flex items-center gap-1">
            {octaneMutation.isPending && <Loader2 className="size-3 animate-spin" />}
            <Switch
              size="sm"
              checked={project.octane}
              disabled={octaneMutation.isPending}
              onCheckedChange={handleOctane}
            />
          </div>
        </div>
        {row !== null && (
          <NativeOctaneServerRow
            row={row}
            pending={restart.isPending || octaneMutation.isPending}
            onRestart={handleRestart}
          />
        )}
      </div>
    </div>
  );
}

/** The project's native Octane server: its state, its last lines once it exited, and the gesture that starts it again. */
function NativeOctaneServerRow({
  row,
  pending,
  onRestart,
}: {
  row: NativeOctaneRow;
  pending: boolean;
  onRestart: () => void;
}) {
  const { t } = useTranslation();
  const label = (() => {
    switch (row.status) {
      case "running":
        return t("Running on port {{port}}", { port: row.port });
      case "starting":
        return t("Starting");
      case "stopped":
        return t("Not running");
      case "exited":
        return t("Exited: {{status}}", { status: row.exitStatus });
    }
  })();
  const output = row.status === "exited" ? row.output : [];

  return (
    <div className="py-3.5">
      <div className="flex items-center justify-between gap-3">
        <div className="flex items-center gap-2 min-w-0">
          <span className="text-sm">{t("Server")}</span>
          <span className="flex items-center gap-1.5 text-xs text-muted-foreground">
            <StatusIndicator tone={row.tone} className="size-2" />
            <span className="truncate">{label}</span>
          </span>
        </div>
        <div className="flex items-center gap-1">
          {pending && <Loader2 className="size-3 animate-spin" />}
          {row.action !== null && (
            <Button variant="outline" size="sm" disabled={pending} onClick={onRestart}>
              {row.action === "restart" ? t("Restart") : t("Start again")}
            </Button>
          )}
        </div>
      </div>
      {output.length > 0 && (
        <pre
          aria-label={t("Last lines of the Octane server")}
          className="mt-2 max-h-48 overflow-y-auto rounded-md bg-muted p-2 font-mono text-xs whitespace-pre-wrap break-all"
        >
          {output.join("\n")}
        </pre>
      )}
    </div>
  );
}
