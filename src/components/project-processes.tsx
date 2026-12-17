import type { ProcessView } from "@/bindings";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { useProjectProcesses, useProcessAction } from "@/hooks/queries/use-projects";
import { getErrorMessage } from "@/lib/utils";
import { DEV_MODE, type Project } from "@/types";

export function hasProjectProcesses(project: Project) {
  return (
    project.mode === DEV_MODE.NATIVE &&
    (project.server === "laravel-go" || project.server === "laravel-rust")
  );
}

/** Whether PHP answers for the project, as the Proxy local renders it. */
export function isServedByPhp(project: Project) {
  const onHandSetPort = project.mode === DEV_MODE.NATIVE && project.manual_port !== null;
  return !hasProjectProcesses(project) && !onHandSetPort;
}

function canStart(state: ProcessView["status"]["state"]) {
  return state === "exited" || state === "stopped";
}

export function ProjectProcesses({ id }: { id: string }) {
  const { t } = useTranslation();
  const { data = [], error } = useProjectProcesses(id);
  const action = useProcessAction(id);
  const labels = {
    running: t("Running"),
    starting: t("Starting"),
    stopped: t("Stopped"),
    paused: t("Paused while sharing"),
  };
  const [selected, select] = useState<string>();
  const failure = error ?? action.error;
  const change = (start: boolean, name: string | null = null) => action.mutate({ start, name });
  return (
    <section className="space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="text-xs font-medium uppercase tracking-wide text-muted-foreground">
          {t("Processes")}
        </h2>
        <div className="flex gap-2">
          <Button size="sm" disabled={action.isPending} onClick={() => change(true)}>
            {t("Start all")}
          </Button>
          <Button
            size="sm"
            variant="outline"
            disabled={action.isPending || !data.length}
            onClick={() => change(false)}
          >
            {t("Stop all")}
          </Button>
        </div>
      </div>
      {failure && (
        <p role="alert" className="text-sm text-destructive">
          {getErrorMessage(failure, t("An error occurred. Please try again."))}
        </p>
      )}
      {data.map(({ name, status, output }) => (
        <div key={name} role="group" aria-label={name} className="space-y-2 border-t pt-2">
          <div className="flex flex-wrap items-center gap-2 wrap-anywhere">
            <span className="text-sm font-medium">{name}</span>
            <span className="flex-1 text-xs text-muted-foreground">
              {status.state === "exited" ? status.reason : labels[status.state]}
            </span>
            <Button
              size="sm"
              variant="ghost"
              aria-expanded={selected === name}
              aria-label={t("Logs {{name}}", { name })}
              onClick={() => select(selected === name ? undefined : name)}
            >
              {t("Logs")}
            </Button>
            <Button
              size="sm"
              variant="outline"
              disabled={action.isPending}
              onClick={() => change(canStart(status.state), name)}
            >
              {canStart(status.state) ? t("Start") : t("Stop")}
            </Button>
          </div>
          {selected === name && (
            <pre className="max-h-60 overflow-auto whitespace-pre-wrap break-all rounded-md bg-muted p-3 font-mono text-xs">
              {output.join("\n")}
            </pre>
          )}
        </div>
      ))}
    </section>
  );
}
