import { useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import {
  ChevronRight,
  Circle,
  CircleCheck,
  CircleX,
  LoaderCircle,
  MinusCircle,
} from "lucide-react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { FormError } from "@/components/ui/form-error";
import { cn, getErrorMessage } from "@/lib/utils";
import {
  canRestore,
  runDuration,
  workflowControls,
  type WorkflowRun,
  type ProductionWorkflow,
  type WorkflowAction,
  type SetupIssue,
} from "@/lib/production-workflow";

function Status({ state }: { state: WorkflowRun["status"] | "waiting" }) {
  const { t } = useTranslation();
  const [Icon, label, style] = (
    {
      succeeded: [CircleCheck, t("Succeeded"), "text-success"],
      failed: [CircleX, t("Failed"), "text-destructive"],
      running: [LoaderCircle, t("In progress"), "text-info motion-safe:animate-spin"],
      cancelled: [MinusCircle, t("Cancelled"), "text-muted-foreground"],
      waiting: [Circle, t("Waiting"), "text-muted-foreground"],
    } as const
  )[state];
  return (
    <>
      <Icon aria-hidden className={cn("size-4 shrink-0", style)} />
      <span className="sr-only">{label}</span>
    </>
  );
}

function RunDetails({ run, repository }: { run: WorkflowRun; repository: string }) {
  const { t } = useTranslation();
  return (
    <div className="space-y-3">
      <div className="grid grid-cols-2 gap-6">
        {run.jobs.map((job, index) => (
          <div key={index} className="space-y-1.5">
            <p className="font-medium">{job.name}</p>
            {job.steps.map((step, i) => (
              <div key={i} className="flex items-center gap-2 text-[13px]">
                <Status state={step.status} />
                <span
                  className={cn(
                    "min-w-0 flex-1",
                    step.status === "failed" && "font-semibold text-destructive",
                  )}
                >
                  {step.name}
                </span>
                <span className="text-muted-foreground tabular-nums">
                  {step.durationSeconds !== undefined
                    ? runDuration(step.durationSeconds)
                    : step.status === "running"
                      ? t("In progress")
                      : step.status === "failed"
                        ? t("Failed")
                        : null}
                </span>
              </div>
            ))}
          </div>
        ))}
      </div>
      <div className="flex justify-end">
        <Button
          size="sm"
          variant="outline"
          onClick={() =>
            void openUrl("https://github.com/" + repository + "/actions/runs/" + run.id).catch(() =>
              toast.error(t("Failed to open URL")),
            )
          }
        >
          {t("Open run on GitHub")}
        </Button>
      </div>
    </div>
  );
}

interface Props {
  workflow: ProductionWorkflow;
  domain: string;
  server: string;
  pending: boolean;
  mutationKey: string[];
  actions: HTMLElement | null;
  children: ReactNode;
}

function SetupNotice({
  issue,
  pending,
  dispatch,
}: {
  issue: SetupIssue;
  pending: boolean;
  dispatch: (action: WorkflowAction) => void;
}) {
  const { t } = useTranslation();
  const message =
    issue.kind === "dns"
      ? t("The domain does not point to {{ip}} yet. Check the DNS record.", { ip: issue.expected })
      : {
          repository: t("Connect this project to a GitHub repository before deploying."),
          permission: t(
            "In Settings, check that your fine-grained GitHub token can access this repository and perform the requested action.",
          ),
          workflow: t(
            "The deployment workflow is missing. Create the file locally, then commit and push it to the default branch.",
          ),
          secrets: t("Linking stopped before GitHub was configured. Resume setup for this site."),
        }[issue.kind];
  return (
    <div className="flex items-center justify-between gap-4 rounded-lg border border-warning/50 bg-warning/5 p-3">
      <p role="status">{message}</p>
      <Button
        size="sm"
        variant="outline"
        disabled={pending}
        onClick={() =>
          dispatch({
            kind:
              issue.kind === "workflow" ? "prepare" : issue.kind === "secrets" ? "resume" : "check",
          })
        }
      >
        {issue.kind === "workflow"
          ? t("Create workflow file")
          : issue.kind === "secrets"
            ? t("Resume setup")
            : t("Check again")}
      </Button>
    </div>
  );
}

export function WorkflowPanel({
  workflow,
  domain,
  server,
  actions,
  children,
  pending,
  mutationKey,
}: Props) {
  const { t, i18n } = useTranslation();
  const { latest, running, failed, cancel, retry, history } = workflowControls(workflow);
  const [restore, setRestore] = useState<{ run: WorkflowRun; active?: string } | null>(null);
  const client = useQueryClient();
  const operation = useMutation({
    mutationKey,
    mutationFn: (action: WorkflowAction) => workflow.dispatch(action),
    onSuccess: () => setRestore(null),
  });
  const busy = pending || operation.isPending;
  const blocked = busy || running || !!workflow.issue;
  function dispatch(action: WorkflowAction) {
    if (!busy && !client.isMutating({ mutationKey })) operation.mutate(action);
  }
  const eligible =
    restore &&
    restore.active === workflow.activeDigest &&
    workflow.runs.some(
      (run) =>
        run.id === restore.run.id &&
        run.commit === restore.run.commit &&
        run.digest === restore.run.digest &&
        canRestore(workflow.activeDigest, run),
    );
  const title = running
    ? t("Deployment in progress")
    : failed
      ? t("Deployment failed")
      : t("Deployments");
  const error = (
    <FormError
      message={operation.error ? getErrorMessage(operation.error, t("Operation failed")) : null}
    />
  );
  return (
    <>
      {actions &&
        createPortal(
          <>
            {cancel && (
              <Button
                variant="outline"
                className="rounded-full text-[13px]"
                disabled={busy}
                onClick={() => dispatch({ kind: "cancel", runId: latest.id })}
              >
                {t("Cancel")}
              </Button>
            )}
            <Button
              className="w-36 rounded-full text-[13px]"
              disabled={blocked}
              onClick={() =>
                dispatch(retry ? { kind: "retry", runId: latest.id } : { kind: "deploy" })
              }
            >
              {retry ? t("Re-run") : t("Deploy")}
            </Button>
          </>,
          actions,
        )}
      <div className="flex items-center justify-between gap-3">
        <h2 aria-live="polite" className="shrink-0 text-xl font-semibold tracking-tight">
          {title}
        </h2>
        <span
          className="min-w-0 truncate text-sm text-muted-foreground"
          title={workflow.repository + " · " + workflow.branch}
        >
          {workflow.repository} · {workflow.branch}
        </span>
      </div>
      {!restore && error}
      {workflow.issue && (
        <SetupNotice issue={workflow.issue} pending={busy || running} dispatch={dispatch} />
      )}
      {(running || failed) && (
        <section
          className={cn(
            "space-y-3 rounded-xl border p-4 [overflow-wrap:anywhere]",
            failed ? "border-destructive/50 bg-destructive/5" : "border-info/50 bg-info/5",
          )}
        >
          <div className="flex items-center gap-2">
            <Status state={latest.status} />
            <code className="text-xs">{latest.commit.slice(0, 7)}</code>
            <span className="min-w-0 flex-1 font-medium">{latest.title}</span>
            <span className="tabular-nums">{runDuration(latest.durationSeconds)}</span>
          </div>
          <RunDetails run={latest} repository={workflow.repository} />
          {running && !cancel && (
            <p className="text-muted-foreground">
              {t("Cancellation is unavailable during rollout.")}
            </p>
          )}
        </section>
      )}
      {children}
      <div className="flex items-center justify-between gap-3 text-sm">
        <h3 className="font-medium">{t("GitHub Actions deployment")}</h3>
        <select
          aria-label={t("Deployment trigger")}
          disabled={blocked}
          className="h-8 rounded-md border bg-background px-2 text-[13px]"
          value={workflow.automatic ? "auto" : "manual"}
          onChange={(event) =>
            dispatch({ kind: "configure", automatic: event.target.value === "auto" })
          }
        >
          <option value="auto">{t("On every push")}</option>
          <option value="manual">{t("On demand only")}</option>
        </select>
      </div>
      {workflow.runs.length === 0 && (
        <p className="text-muted-foreground">{t("No workflow runs yet.")}</p>
      )}
      <div>
        {history.length > 0 && (
          <div className="flex items-center gap-2 border-b pb-2 pl-6 text-xs text-muted-foreground">
            <span className="w-14">{t("Commit")}</span>
            <span className="flex-1">{t("Deployment")}</span>
            <span>{t("Duration")}</span>
          </div>
        )}
        <ol className="divide-y">
          {history.map((run) => (
            <li key={run.id} className="relative py-2">
              <details className="group/run">
                <summary className="flex cursor-pointer items-center gap-2 rounded-md focus-visible:outline-2">
                  <Status state={run.status} />
                  <code className="w-14 text-xs">{run.commit.slice(0, 7)}</code>
                  <span
                    className={cn(
                      "min-w-0 flex-1",
                      canRestore(workflow.activeDigest, run) && "pr-48",
                    )}
                  >
                    <span className="flex items-center gap-1">
                      <span className="truncate font-medium" title={run.title}>
                        {run.title}
                      </span>
                      <ChevronRight className="size-3.5 shrink-0 text-muted-foreground group-open/run:rotate-90" />
                      {run.digest && run.digest === workflow.activeDigest && (
                        <span className="shrink-0 text-xs font-medium text-success">
                          {t("Current version")}
                        </span>
                      )}
                    </span>
                    <span className="block truncate text-xs text-muted-foreground">
                      {run.author} ·{" "}
                      {new Date(run.startedAt).toLocaleString(i18n.language, {
                        dateStyle: "medium",
                        timeStyle: "short",
                      })}
                    </span>
                  </span>
                  <span className="text-[13px] tabular-nums">
                    {runDuration(run.durationSeconds)}
                  </span>
                </summary>
                <div className="mt-2 rounded-lg bg-muted/50 p-3">
                  <p className="mb-2">{run.title}</p>
                  <RunDetails run={run} repository={workflow.repository} />
                </div>
              </details>
              {canRestore(workflow.activeDigest, run) && (
                <Button
                  size="sm"
                  variant="ghost"
                  className="absolute top-2.5 right-14 text-[13px]"
                  disabled={blocked}
                  onClick={() => {
                    operation.reset();
                    setRestore({ run, active: workflow.activeDigest });
                  }}
                >
                  {t("Restore this version")}
                </Button>
              )}
            </li>
          ))}
        </ol>
      </div>
      <Dialog
        open={!!restore}
        onOpenChange={(open) => {
          if (!open && !operation.isPending) {
            setRestore(null);
            operation.reset();
          }
        }}
      >
        <DialogContent showCloseButton={false}>
          <DialogHeader>
            <DialogTitle>{t("Restore this version")}</DialogTitle>
            <DialogDescription>
              {t("Deploy {{commit}} to {{domain}} on {{server}} without rebuilding the image?", {
                commit: restore?.run.commit ?? "",
                server,
                domain,
              })}{" "}
              {workflow.automatic
                ? t("The next push will deploy the default branch again.")
                : t("The next push will not deploy automatically.")}
            </DialogDescription>
          </DialogHeader>
          {error}
          <DialogFooter>
            <Button
              variant="outline"
              disabled={operation.isPending}
              onClick={() => {
                setRestore(null);
                operation.reset();
              }}
            >
              {t("Cancel")}
            </Button>
            <Button
              disabled={blocked || !eligible}
              onClick={() => {
                if (!blocked && eligible && restore.run.digest)
                  dispatch({ kind: "restore", digest: restore.run.digest });
              }}
            >
              {t("Restore this version")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
