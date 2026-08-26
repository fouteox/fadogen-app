import { beforeEach, expect, test } from "bun:test";
import type { ImagePullProgress } from "@/types";
import { mergeDisplayedProgress, selectDisplayedProgress, useImagePullStore } from "./image-pull";

const pull = (batch: number, reference: string): ImagePullProgress => ({
  batch,
  reference,
  index: 1,
  total: 1,
});

beforeEach(() => {
  useImagePullStore.setState({ batches: {}, closed: [] });
});

test("a backend batch unknown to the store is displayed", () => {
  // Batch A emitted its only progress before the app-root listeners
  // mounted: the store never saw it, only the polled backend mirror did.
  const merged = mergeDisplayedProgress(
    useImagePullStore.getState(),
    pull(1, "docker.io/axllent/mailpit:v1.30.1"),
  );
  expect(merged?.batch).toBe(1);
});

test("a pre-mount backend batch survives an unrelated batch's lifecycle", () => {
  // Batch A (pre-mount) still pulls while batch B lives and completes in
  // the store: A must stay visible through the backend mirror — a global
  // authority flag would hide it after B's first event.
  const { setProgress, clearBatch } = useImagePullStore.getState();
  setProgress(pull(2, "docker.io/serversideup/php:8.4.24-frankenphp"));
  clearBatch(2);
  const merged = mergeDisplayedProgress(
    useImagePullStore.getState(),
    pull(1, "docker.io/axllent/mailpit:v1.30.1"),
  );
  expect(merged?.batch).toBe(1);
});

test("a batch the store saw complete is never resurrected by a stale poll", () => {
  // The polled status can lag: after the store processed B's completion,
  // a stale response still carrying B must not re-display it.
  const { setProgress, clearBatch } = useImagePullStore.getState();
  setProgress(pull(2, "docker.io/serversideup/php:8.4.24-frankenphp"));
  clearBatch(2);
  const merged = mergeDisplayedProgress(
    useImagePullStore.getState(),
    pull(2, "docker.io/serversideup/php:8.4.24-frankenphp"),
  );
  expect(merged).toBeNull();
});

test("the newest of store and backend batches wins", () => {
  useImagePullStore.getState().setProgress(pull(3, "docker.io/library/redis:8.10.1"));
  const merged = mergeDisplayedProgress(
    useImagePullStore.getState(),
    pull(1, "docker.io/axllent/mailpit:v1.30.1"),
  );
  expect(merged?.batch).toBe(3);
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
