import "@/i18n";
import { afterEach, describe, expect, test } from "bun:test";
import { getDefaultNormalizer, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands, type MockCommandHandlers } from "@/bindings";
import { singletonServiceQueries } from "@/lib/queries/singleton-service";
import { singletonServiceKeys, type CredentialedService } from "@/lib/query-keys";
import { renderWithProviders } from "@/test/render";
import type { AppError, ServiceCredentials } from "@/types";
import { EnvVariablesDialog } from "./env-variables-dialog";

afterEach(() => {
  // The mock runtime is global: left standing, it would answer the next
  // test's commands, which is Tauri's own caution.
  clearMocks();
});

/** The one command that answers for each service's block. */
const HANDLERS: Record<
  CredentialedService,
  (answer: () => ServiceCredentials) => Partial<MockCommandHandlers>
> = {
  garage: (answer) => ({ getGarageCredentials: answer }),
  typesense: (answer) => ({ getTypesenseCredentials: answer }),
};

/** Whatever the backend composes: the dialog shows it as it comes, the real
 *  block living in the backend alone. */
const BLOCK: ServiceCredentials = {
  envVars: [
    ["SERVICE_HOST", "127.0.0.1"],
    ["SERVICE_PORT", "4910"],
  ],
  envString: "SERVICE_HOST=127.0.0.1\nSERVICE_PORT=4910",
};

const ABSENT: AppError = {
  kind: "notInstalled",
  message: "Garage is not installed",
  args: { name: "Garage" },
};

/** Matches the block line for line, where the default normalizer would
 *  fold its newlines into spaces. */
const EXACTLY = { normalizer: getDefaultNormalizer({ trim: false, collapseWhitespace: false }) };

/**
 * The dialog as `service`'s page renders it, under a mocked backend in which
 * only that service's command answers, with `answer`, and nothing reaches a
 * real backend. Nothing is seeded: the block reaching the dialog through the
 * command is what these tests watch. Returns the commands the dialog sent.
 */
async function renderDialog(
  service: CredentialedService,
  answer: () => ServiceCredentials,
  { open = true }: { open?: boolean } = {},
) {
  const { calls } = mockCommands(HANDLERS[service](answer));
  const { client } = await renderWithProviders(
    <EnvVariablesDialog
      open={open}
      onOpenChange={() => {}}
      serviceName={service}
      env={{ query: singletonServiceQueries.credentials(service) }}
    />,
  );
  return { client, calls };
}

const copyButton = () => screen.getByRole("button", { name: "Copy" });

describe.each(Object.keys(HANDLERS) as CredentialedService[])(
  "the variables dialog of %s",
  (service) => {
    test("shows the block its own command composes, ready to copy", async () => {
      await renderDialog(service, () => BLOCK);

      await waitFor(() => expect(screen.getByText(BLOCK.envString, EXACTLY)).toBeTruthy());
      expect(copyButton().hasAttribute("disabled")).toBe(false);
    });
  },
);

describe("the variables dialog of a shared service", () => {
  test("asks the backend nothing while it is closed", async () => {
    const { calls } = await renderDialog("garage", () => BLOCK, { open: false });

    expect(calls).toEqual([]);
  });

  test("offers nothing to copy for a service the backend reports absent", async () => {
    await renderDialog("garage", () => {
      // A thrown plain object is what a failing command answers.
      throw ABSENT;
    });

    await waitFor(() => expect(screen.getByText("Garage is not installed")).toBeTruthy());
    expect(copyButton().hasAttribute("disabled")).toBe(true);
  });

  test("says an unreadable configuration as such, never as an absent service", async () => {
    const unreadable: AppError = {
      kind: "invalidInput",
      message: "Invalid input: Invalid port value in database: 70000",
      args: { detail: "Invalid port value in database: 70000" },
    };
    await renderDialog("garage", () => {
      throw unreadable;
    });

    await waitFor(() =>
      expect(screen.getByText("Invalid input: Invalid port value in database: 70000")).toBeTruthy(),
    );
    expect(screen.queryByText("Garage is not installed")).toBeNull();
    expect(copyButton().hasAttribute("disabled")).toBe(true);
  });

  test("drops a block its refetch no longer confirms", async () => {
    let absent = false;
    const { client } = await renderDialog("garage", () => {
      if (absent) throw ABSENT;
      return BLOCK;
    });
    await waitFor(() => expect(screen.getByText(BLOCK.envString, EXACTLY)).toBeTruthy());

    // The service went away while its block was in the cache.
    absent = true;
    await client.invalidateQueries({ queryKey: singletonServiceKeys.garage() });

    await waitFor(() => expect(screen.getByText("Garage is not installed")).toBeTruthy());
    expect(screen.queryByText(BLOCK.envString, EXACTLY)).toBeNull();
    expect(copyButton().hasAttribute("disabled")).toBe(true);
  });

  test("follows a port change, which invalidates the service's status", async () => {
    const moved: ServiceCredentials = {
      envVars: [["SERVICE_PORT", "4920"]],
      envString: "SERVICE_PORT=4920",
    };
    let answer = BLOCK;
    const { client } = await renderDialog("garage", () => answer);
    await waitFor(() => expect(screen.getByText(BLOCK.envString, EXACTLY)).toBeTruthy());

    // What the page's configuration gesture does once the port is saved.
    answer = moved;
    await client.invalidateQueries({ queryKey: singletonServiceKeys.garage() });

    await waitFor(() => expect(screen.getByText(moved.envString, EXACTLY)).toBeTruthy());
  });
});
