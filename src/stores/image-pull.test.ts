import { beforeEach, expect, test } from "bun:test";
import type { ImagePullProgress } from "@/types";
import { selectDisplayedProgress, useImagePullStore } from "./image-pull";

const pull = (batch: number, reference: string): ImagePullProgress => ({
  batch,
  reference,
  index: 1,
  total: 1,
});

beforeEach(() => {
  useImagePullStore.setState({ batches: {}, live: false });
});

test("the store only becomes authoritative once an event arrived", () => {
  // Before any event, the polled mode status is the source of truth: a
  // pull can start before the app-root listeners mount, and Tauri events
  // are not replayed. The first event — a progress OR a completion —
  // makes the live stream authoritative, an empty display included.
  expect(useImagePullStore.getState().live).toBeFalse();
  useImagePullStore.getState().setProgress(pull(1, "docker.io/axllent/mailpit:v1.30.1"));
  expect(useImagePullStore.getState().live).toBeTrue();
});

test("a completion alone also makes the store authoritative", () => {
  useImagePullStore.getState().clearBatch(1);
  expect(useImagePullStore.getState().live).toBeTrue();
});

test("the newest batch is displayed while several run", () => {
  const { setProgress } = useImagePullStore.getState();
  setProgress(pull(1, "docker.io/serversideup/php:8.4.24-frankenphp"));
  setProgress(pull(2, "docker.io/axllent/mailpit:v1.30.1"));
  expect(selectDisplayedProgress(useImagePullStore.getState())?.batch).toBe(2);
});

test("a completed overlapping batch does not hide the one still pulling", () => {
  // Batch A (a slow startup pull) is overlapped by batch B (a switch): B
  // completes first. A single displayed slot would go blank for the rest
  // of A's download — A emits no further progress for its only image.
  const { setProgress, clearBatch } = useImagePullStore.getState();
  setProgress(pull(1, "docker.io/serversideup/php:8.4.24-frankenphp"));
  setProgress(pull(2, "docker.io/axllent/mailpit:v1.30.1"));
  clearBatch(2);
  expect(selectDisplayedProgress(useImagePullStore.getState())?.batch).toBe(1);
});

test("closing every batch clears the display", () => {
  const { setProgress, clearBatch } = useImagePullStore.getState();
  setProgress(pull(1, "docker.io/axllent/mailpit:v1.30.1"));
  clearBatch(1);
  expect(selectDisplayedProgress(useImagePullStore.getState())).toBeNull();
});

test("the re-publication sentinel batch 0 clears nothing", () => {
  const { setProgress, clearBatch } = useImagePullStore.getState();
  setProgress(pull(1, "docker.io/axllent/mailpit:v1.30.1"));
  clearBatch(0);
  expect(selectDisplayedProgress(useImagePullStore.getState())?.batch).toBe(1);
});
