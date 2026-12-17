import { withRouter } from "@/test/router";
import { afterEach, describe, expect, test } from "bun:test";
import {
  cleanup,
  fireEvent,
  screen,
  waitFor,
  waitForElementToBeRemoved,
} from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { Toaster, toast } from "sonner";
import type { AppError, ServiceCredentials } from "@/bindings";
// The translator `main.tsx` initializes, which the error messages read
// outside the React tree.
import "@/i18n";
import { modeKeys, singletonServiceKeys } from "@/lib/query-keys";
import { resetServiceOperations } from "@/test/datastore";
import { MACOS_BUILDS } from "@/test/platform";
import { renderWithProviders, testQueryClient } from "@/test/render";
import type { GarageStatusResponse, ServiceRunStatus } from "@/types";
import { garagePage } from "./garage-page";

afterEach(async () => {
  // The logs unlisten when the page unmounts, one promise later, and that
  // goes through the mocked IPC: the tree comes down first, the mock after.
  cleanup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
  // sonner hands a newly mounted toaster the toasts still active, and an
  // operation left pending would keep the service marked as operating.
  toast.dismiss();
  resetServiceOperations();
});

function garageStatus(status: ServiceRunStatus): GarageStatusResponse {
  return {
    status,
    startupError: null,
    config:
      status === "not_installed"
        ? null
        : {
            version: "2.1.0",
            archiveSha256: "a".repeat(64),
            s3Port: 3900,
            autoStart: true,
            isInitialized: true,
            rpcSecret: "secret",
            installedAt: "2026-09-25T00:00:00Z",
          },
    latestVersion: null,
    updateAvailable: false,
  };
}

const CREDENTIALS: ServiceCredentials = {
  envVars: [["AWS_BUCKET", "your-bucket-name"]],
  envString: "AWS_BUCKET=your-bucket-name",
};

/** What `create_garage_bucket` answers for a name that breaks a rule. */
const REFUSED_NAME: AppError = {
  kind: "bucketNameCharacters",
  message: "The bucket name {{name}} may only hold lowercase letters, digits, periods and hyphens",
  args: { name: "My_Bucket" },
};

/** What it answers when Garage itself fails. */
const GARAGE_FAILURE: AppError = {
  kind: "garageBucketFailed",
  message: "garage bucket {{command}} failed: {{detail}}",
  args: { command: "allow", detail: "Error: no such key" },
};

/**
 * The Garage page as its route renders it, next to the toaster `main.tsx`
 * mounts, on a platform that serves its native build, its status seeded
 * where the page reads it, under a mocked IPC
 * whose bucket creation answers `create` and whose stop answers `stop`.
 */
async function renderGarage(
  status: ServiceRunStatus,
  create: (name: string) => unknown = () => null,
  stop: () => unknown = () => null,
) {
  const created: string[] = [];
  mockIPC((cmd, args) => {
    switch (cmd) {
      case "get_native_builds":
        return MACOS_BUILDS;
      case "get_garage_status":
        return garageStatus(status);
      case "get_garage_credentials":
        return CREDENTIALS;
      case "get_garage_logs":
        return [];
      case "stop_garage":
        return stop();
      case "create_garage_bucket": {
        const name = (args as { name: string }).name;
        created.push(name);
        return create(name);
      }
      default:
        return null;
    }
  });
  const client = testQueryClient();
  client.setQueryData(singletonServiceKeys.garage(), garageStatus(status));
  client.setQueryData(singletonServiceKeys.logs("garage"), []);
  client.setQueryData(singletonServiceKeys.credentials("garage"), CREDENTIALS);
  client.setQueryData(modeKeys.nativeBuilds(), MACOS_BUILDS);
  const { Component } = garagePage;
  await renderWithProviders(
    <>
      {withRouter(<Component />)}
      <Toaster />
    </>,
    { client },
  );
  /** What a refetch of the status does under the mounted page. */
  const observe = (next: ServiceRunStatus) =>
    client.setQueryData(singletonServiceKeys.garage(), garageStatus(next));
  return { created, observe };
}

const CREATE_BUCKET = "Create bucket";

/** Whether the dialog of the gesture is open. A boolean rather than the
 *  field itself: a failed `expect` prints what it received, and printing a
 *  mounted input with its React fibers outlasts the `waitFor` it runs in. */
const dialogOpen = () => screen.queryByLabelText("Bucket name") !== null;

async function submitBucket(name: string) {
  fireEvent.click(screen.getByTitle(CREATE_BUCKET));
  const field = await screen.findByLabelText("Bucket name");
  fireEvent.change(field, { target: { value: name } });
  fireEvent.click(screen.getByRole("button", { name: "Create" }));
}

describe("the bucket gesture of the Garage page", () => {
  test("is not offered while Garage is not installed", async () => {
    await renderGarage("not_installed");
    expect(screen.queryByTitle(CREATE_BUCKET)).toBeNull();
  });

  test("is not offered while Garage is stopped", async () => {
    await renderGarage("stopped");
    expect(screen.getByTitle("Start")).toBeTruthy();
    expect(screen.queryByTitle(CREATE_BUCKET)).toBeNull();
  });

  test("is offered while Garage runs, and withdrawn once it stops", async () => {
    const { observe } = await renderGarage("running");
    expect(screen.getByTitle(CREATE_BUCKET)).toBeTruthy();

    observe("stopped");

    await waitForElementToBeRemoved(() => screen.queryByTitle(CREATE_BUCKET));
  });

  test("is withdrawn while an operation on Garage is in progress", async () => {
    const stopping = Promise.withResolvers<null>();
    await renderGarage("running", undefined, () => stopping.promise);
    const offered = () => screen.queryByTitle(CREATE_BUCKET) !== null;

    fireEvent.click(screen.getByTitle("Stop"));

    await waitFor(() => expect(offered()).toBe(false));
    // The stop is refused, so Garage still runs once the operation ends.
    stopping.reject({
      kind: "notRunning",
      message: "Service {{name}} is not running",
      args: { name: "garage" },
    });
    await waitFor(() => expect(offered()).toBe(true));
  });

  test("sends the typed name, then closes its dialog and says the bucket is ready", async () => {
    const { created } = await renderGarage("running");

    await submitBucket("  media-files ");

    await waitFor(() => expect(dialogOpen()).toBe(false));
    expect(created).toEqual(["media-files"]);
    expect(await screen.findByText("Bucket media-files is ready")).toBeTruthy();
  });

  test("says in its dialog which rule a refused name breaks", async () => {
    await renderGarage("running", () => {
      throw REFUSED_NAME;
    });

    await submitBucket("My_Bucket");

    await waitFor(() =>
      expect(
        screen.getByText(
          "The bucket name My_Bucket may only hold lowercase letters, digits, periods and hyphens",
        ),
      ).toBeTruthy(),
    );
    expect(dialogOpen()).toBe(true);
  });

  test("says in its dialog how Garage failed", async () => {
    await renderGarage("running", () => {
      throw GARAGE_FAILURE;
    });

    await submitBucket("uploads");

    await waitFor(() =>
      expect(screen.getByText("garage bucket allow failed: Error: no such key")).toBeTruthy(),
    );
    expect(dialogOpen()).toBe(true);
  });

  test("starts from an empty dialog, without the last refusal", async () => {
    await renderGarage("running", () => {
      throw REFUSED_NAME;
    });
    await submitBucket("My_Bucket");
    await waitFor(() => expect(screen.getByText(/My_Bucket may only hold/)).toBeTruthy());

    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(dialogOpen()).toBe(false));
    fireEvent.click(screen.getByTitle(CREATE_BUCKET));

    const field = await screen.findByLabelText("Bucket name");
    expect((field as HTMLInputElement).value).toBe("");
    expect(screen.queryByText(/My_Bucket may only hold/)).toBeNull();
  });
});

describe("the block of variables of the Garage page", () => {
  test("says the bucket AWS_BUCKET names must exist, and where to create it", async () => {
    await renderGarage("running");

    fireEvent.click(screen.getByTitle("Environment Variables"));

    expect(
      await screen.findByText(
        "The bucket AWS_BUCKET names must exist: create it with the Create bucket button of this page, while Garage runs.",
      ),
    ).toBeTruthy();
  });
});
