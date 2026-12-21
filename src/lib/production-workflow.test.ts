import { expect, test } from "bun:test";
import { workflowFixture } from "@/test/production";
import { canRestore, runDuration, workflowControls } from "./production-workflow";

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

test("only a successful different verified image can replace a known version", () => {
  const { activeDigest, runs } = workflowFixture();
  const target = runs[2];
  expect(canRestore(activeDigest, target)).toBe(true);
  expect(canRestore(activeDigest, runs[1])).toBe(false);
  expect(canRestore(activeDigest, { ...target, status: "failed" })).toBe(false);
  for (const digest of [undefined, "", "sha256:abc", "sha256:" + "z".repeat(64)]) {
    expect(canRestore(digest, target)).toBe(false);
    expect(canRestore(activeDigest, { ...target, digest })).toBe(false);
  }
});
