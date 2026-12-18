import { expect, test } from "bun:test";
import { workflowFixture } from "@/test/production";
import { runDuration, workflowControls } from "./production-workflow";

test("running jobs leave history and only cancellable jobs offer cancellation", () => {
  const workflow = workflowFixture();
  const active = workflowControls(workflow);
  expect(active.history).toEqual(workflow.runs.slice(1));
  expect(active.cancel).toBe(true);
  expect(workflowControls({ ...workflow, canCancel: false }).cancel).toBe(false);
  expect(workflowControls({ ...workflow, runs: [] }).running).toBe(false);
  expect(runDuration(3601)).toBe("60:01");
});

test("only failed runs within the retry window can be retried", () => {
  const failed = workflowFixture("failed");
  expect(workflowControls(failed).retry).toBe(true);
  expect(workflowControls({ ...failed, canRetry: false }).retry).toBe(false);
  expect(workflowControls(workflowFixture("succeeded")).retry).toBe(false);
  expect(workflowControls(workflowFixture("cancelled")).retry).toBe(false);
});
