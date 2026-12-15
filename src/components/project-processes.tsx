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

export function ProjectActivity({ id }: { id: string }) {
  const { t } = useTranslation();
  const { data } = useProjectProcesses(id);
  if (!data?.length) return null;
  const server = data.find((p) => p.name === "dev:server");
  const status = server?.status.state;
  return (
    <span className="text-xs text-muted-foreground">
      {status === "running" ? t("Running") : status === "starting" ? t("Starting") : t("Stopped")}
    </span>
  );
}

export function ProjectProcesses({ id }: { id: string }) {
  const { t } = useTranslation();
  const { data = [], error } = useProjectProcesses(id);
  const action = useProcessAction(id);
  const [selected, select] = useState<string>();
  const failure = error ?? action.error;
  const change = (start: boolean, name: string | null = null) => action.mutate({ start, name });
  return (
    <section className="space-y-3">
      <div className="flex items-center justify-between gap-2">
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
        <div key={name} className="space-y-2 border-t pt-2">
          <div className="flex items-center gap-2">
            <span className="text-sm font-medium">{name}</span>
            <span className="flex-1 text-xs text-muted-foreground">
              {status.state === "running"
                ? t("Running")
                : status.state === "starting"
                  ? t("Starting")
                  : status.state === "paused"
                    ? t("Paused while sharing")
                    : status.reason}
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
              onClick={() => change(status.state === "exited", name)}
            >
              {status.state === "exited" ? t("Start") : t("Stop")}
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
