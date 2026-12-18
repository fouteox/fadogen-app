/** A site-scoped presentation contract. Workflow data is separate from SSH observations. */
export interface WorkflowRun {
  id: number;
  commit: string;
  title: string;
  author: string;
  startedAt: string;
  durationSeconds: number;
  status: "running" | "failed" | "succeeded" | "cancelled";
  jobs: {
    name: string;
    steps: { name: string; status: WorkflowRun["status"] | "waiting"; durationSeconds?: number }[];
  }[];
  /** A verified image eligible for redeployment without a build. */
  digest?: string;
}

export type SetupIssue =
  | { kind: "repository" | "permission" | "workflow" | "secrets" }
  | { kind: "dns"; expected: string };

export type WorkflowAction =
  | { kind: "check" | "prepare" | "resume" }
  | { kind: "deploy" }
  | { kind: "retry" | "cancel"; runId: number }
  | { kind: "restore"; digest: string }
  | { kind: "configure"; automatic: boolean };

export interface ProductionWorkflow {
  siteId: string;
  repository: string;
  branch: string;
  automatic: boolean;
  canCancel: boolean;
  canRetry: boolean;
  activeDigest?: string;
  issue?: SetupIssue;
  /** Newest first. */
  runs: WorkflowRun[];
  dispatch: (action: WorkflowAction) => Promise<void>;
}

export function runDuration(seconds: number) {
  return Math.floor(seconds / 60) + ":" + String(seconds % 60).padStart(2, "0");
}

export function canRestore(active: string | undefined, run: WorkflowRun) {
  const valid = /^sha256:[a-f0-9]{64}$/;
  return (
    run.status === "succeeded" &&
    valid.test(active ?? "") &&
    valid.test(run.digest ?? "") &&
    active !== run.digest
  );
}

export function workflowControls(workflow: ProductionWorkflow) {
  const latest = workflow.runs.find((run) => run.status === "running") ?? workflow.runs[0];
  const running = latest?.status === "running";
  const failed = latest?.status === "failed";
  return {
    latest,
    failed,
    running,
    cancel: running && workflow.canCancel,
    retry: failed && workflow.canRetry,
    history:
      running || failed ? workflow.runs.filter((run) => run.id !== latest.id) : workflow.runs,
  };
}
