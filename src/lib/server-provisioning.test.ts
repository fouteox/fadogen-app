import { describe, expect, test } from "bun:test";
import {
  deriveFailure,
  deriveServerPhase,
  isRunActive,
  type ProvisioningSignals,
} from "./server-provisioning";
import { SERVER_STATUS } from "@/types";

function signals(over: Partial<ProvisioningSignals> = {}): ProvisioningSignals {
  return {
    status: SERVER_STATUS.READY,
    isProvisioned: false,
    startedHere: false,
    hasLogs: false,
    isMutating: false,
    hasMutationError: false,
    ...over,
  };
}

describe("deriveServerPhase", () => {
  test("waiting_for_ip with no run shows the waiting phase", () => {
    expect(deriveServerPhase(signals({ status: SERVER_STATUS.WAITING_FOR_IP }))).toBe(
      "waiting-for-ip",
    );
  });

  test("a provisioned server shows the overview phase", () => {
    expect(deriveServerPhase(signals({ status: SERVER_STATUS.READY, isProvisioned: true }))).toBe(
      "provisioned",
    );
  });

  test("a pending mutation is provisioning even before the status flips", () => {
    expect(deriveServerPhase(signals({ status: SERVER_STATUS.READY, isMutating: true }))).toBe(
      "provisioning",
    );
  });

  test("a live run with streamed logs is provisioning", () => {
    expect(
      deriveServerPhase(
        signals({ status: SERVER_STATUS.PROVISIONING, startedHere: true, hasLogs: true }),
      ),
    ).toBe("provisioning");
  });

  test("a not-yet-started custom server is treated as provisioning (auto-start imminent)", () => {
    expect(deriveServerPhase(signals({ status: SERVER_STATUS.READY }))).toBe("provisioning");
  });

  test("a failed status with no live run shows the failed phase", () => {
    expect(deriveServerPhase(signals({ status: SERVER_STATUS.FAILED }))).toBe("failed");
  });

  test("a mutation error shows the failed phase", () => {
    expect(
      deriveServerPhase(signals({ status: SERVER_STATUS.READY, hasMutationError: true })),
    ).toBe("failed");
  });

  test("an orphaned provisioning status (crash mid-run) shows the failed phase", () => {
    // `provisioning` with nothing started here, no pending mutation, no logs.
    expect(deriveServerPhase(signals({ status: SERVER_STATUS.PROVISIONING }))).toBe("failed");
  });

  test("an orphan with buffered logs is still a live run, not failed", () => {
    expect(deriveServerPhase(signals({ status: SERVER_STATUS.PROVISIONING, hasLogs: true }))).toBe(
      "provisioning",
    );
  });

  test("a mutation error during a stale `provisioning` status shows failed, not a live run", () => {
    // The mutation rejected but the backend's `failed` broadcast hasn't landed
    // yet, so the status still reads `provisioning` for our own run. The mutation
    // error must win, so the user gets Retry + the error, not a dead Cancel.
    expect(
      deriveServerPhase(
        signals({
          status: SERVER_STATUS.PROVISIONING,
          startedHere: true,
          hasLogs: true,
          hasMutationError: true,
        }),
      ),
    ).toBe("failed");
  });
});

describe("isRunActive", () => {
  test("true while a mutation is pending", () => {
    expect(isRunActive(signals({ isMutating: true }))).toBe(true);
  });

  test("true for a live provisioning run", () => {
    expect(isRunActive(signals({ status: SERVER_STATUS.PROVISIONING, hasLogs: true }))).toBe(true);
  });

  test("false for an orphaned run", () => {
    expect(isRunActive(signals({ status: SERVER_STATUS.PROVISIONING }))).toBe(false);
  });

  test("false once the mutation errored, even while the status still says provisioning", () => {
    expect(
      isRunActive(
        signals({
          status: SERVER_STATUS.PROVISIONING,
          startedHere: true,
          hasLogs: true,
          hasMutationError: true,
        }),
      ),
    ).toBe(false);
  });

  test("false for a provisioned server", () => {
    expect(isRunActive(signals({ isProvisioned: true }))).toBe(false);
  });
});

describe("deriveFailure", () => {
  test("null when not in the failed phase", () => {
    expect(deriveFailure(signals({ isProvisioned: true }))).toBeNull();
    expect(deriveFailure(signals({ isMutating: true }))).toBeNull();
  });

  test("mutation error takes precedence and carries the 'error' cause", () => {
    expect(deriveFailure(signals({ hasMutationError: true }))).toBe("error");
  });

  test("an orphaned run reports the 'interrupted' cause", () => {
    expect(deriveFailure(signals({ status: SERVER_STATUS.PROVISIONING }))).toBe("interrupted");
  });

  test("a persisted failed status reports the 'generic' cause", () => {
    expect(deriveFailure(signals({ status: SERVER_STATUS.FAILED }))).toBe("generic");
  });
});
