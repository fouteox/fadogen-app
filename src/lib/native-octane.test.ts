import { describe, expect, test } from "bun:test";
import {
  NATIVE_OCTANE_STARTING_INTERVAL,
  NATIVE_OCTANE_WATCH_INTERVAL,
  nativeOctanePollInterval,
  nativeOctaneRow,
  octaneDescription,
  showsNativeOctane,
} from "./native-octane";
import { DEV_MODE, type NativeOctaneState } from "@/types";

const RUNNING: NativeOctaneState = { state: "running", port: 49160 };
const EXITED: NativeOctaneState = {
  state: "exited",
  status: "exit status: 255",
  output: [
    "INFO  Server running…",
    "Error: listen tcp 127.0.0.1:49160: bind: address already in use",
  ],
};

describe("the native Octane server a project page reads", () => {
  test("is shown in the Native mode only", () => {
    expect(showsNativeOctane(DEV_MODE.NATIVE)).toBe(true);
    expect(showsNativeOctane(DEV_MODE.CONTAINER)).toBe(false);
  });

  test("is polled fast while it starts and slowly while there is one to watch", () => {
    expect(nativeOctanePollInterval({ state: "starting" })).toBe(NATIVE_OCTANE_STARTING_INTERVAL);
    for (const state of [RUNNING, EXITED, { state: "stopped" } as const]) {
      expect(nativeOctanePollInterval(state)).toBe(NATIVE_OCTANE_WATCH_INTERVAL);
    }
  });

  test("is not polled where no server runs, nor before its first answer", () => {
    expect(nativeOctanePollInterval({ state: "off" })).toBe(false);
    expect(nativeOctanePollInterval(undefined)).toBe(false);
  });
});

describe("what the Octane toggle says it does", () => {
  test("names the pod in the Container mode and FrankenPHP in the Native mode", () => {
    expect(octaneDescription(DEV_MODE.CONTAINER)).toBe("pod");
    expect(octaneDescription(DEV_MODE.NATIVE)).toBe("native");
  });
});

describe("the server row of a project page", () => {
  test("shows no row where no native server is wanted", () => {
    // A state read before a switch stays in the cache after it.
    expect(nativeOctaneRow(DEV_MODE.CONTAINER, true, RUNNING)).toBeNull();
    expect(nativeOctaneRow(DEV_MODE.NATIVE, false, RUNNING)).toBeNull();
    expect(nativeOctaneRow(DEV_MODE.NATIVE, true, undefined)).toBeNull();
    expect(nativeOctaneRow(DEV_MODE.NATIVE, true, { state: "off" })).toBeNull();
  });

  test("shows a running server with its port, and offers a restart", () => {
    expect(nativeOctaneRow(DEV_MODE.NATIVE, true, RUNNING)).toEqual({
      tone: "active",
      action: "restart",
      status: "running",
      port: 49160,
    });
  });

  test("offers nothing while a start waits for the server", () => {
    const row = nativeOctaneRow(DEV_MODE.NATIVE, true, { state: "starting" });
    expect(row?.tone).toBe("inactive");
    expect(row?.action).toBeNull();
  });

  test("reads a wanted server that does not run as a failure to start again", () => {
    const stopped = nativeOctaneRow(DEV_MODE.NATIVE, true, { state: "stopped" });
    expect(stopped?.tone).toBe("failed");
    expect(stopped?.action).toBe("start");

    expect(nativeOctaneRow(DEV_MODE.NATIVE, true, EXITED)).toEqual({
      tone: "failed",
      action: "start",
      status: "exited",
      exitStatus: "exit status: 255",
      output: [
        "INFO  Server running…",
        "Error: listen tcp 127.0.0.1:49160: bind: address already in use",
      ],
    });
  });
});
