import { afterEach, describe, expect, test } from "bun:test";
import { cleanup, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { Dialog, DialogContent } from "@/components/ui/dialog";
import { renderWithProviders } from "@/test/render";
import type { AppError, GeneratedIdentity } from "@/types";
import { NewUserStep } from "./new-user-step";

afterEach(() => {
  cleanup();
  clearMocks();
});

const IDENTITY: GeneratedIdentity = {
  publicKey: "age1pq1qyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqs3290gq",
  mnemonic: "abandon ability able about above absent absorb abstract absurd abuse access accident",
};

const REFUSED: AppError = {
  kind: "keychain",
  message: "The keychain refused the key",
  args: { detail: "The keychain refused the key" },
};

/**
 * The step as the onboarding dialog shows it, over a backend whose key
 * generation answers only when the test says so: the state the end-to-end
 * suite cannot hold on screen, a real generation taking milliseconds.
 */
async function renderStep() {
  let answer: (outcome: GeneratedIdentity | AppError) => void = () => undefined;
  const generated: GeneratedIdentity[] = [];
  const errors: string[] = [];
  let calls = 0;
  mockIPC((cmd) => {
    if (cmd !== "generate_age_key") throw new Error(`unexpected command ${cmd}`);
    calls += 1;
    return new Promise((resolve, reject) => {
      answer = (outcome) => ("kind" in outcome ? reject(outcome) : resolve(outcome));
    });
  });
  await renderWithProviders(
    <Dialog open>
      <DialogContent>
        <NewUserStep
          onIdentityGenerated={(identity) => generated.push(identity)}
          onError={(message) => errors.push(message)}
        />
      </DialogContent>
    </Dialog>,
  );
  return {
    answer: (outcome: GeneratedIdentity | AppError) => answer(outcome),
    generated,
    errors,
    calls: () => calls,
  };
}

const generating = () => screen.queryByText("Generating...") !== null;

describe("the key generation step", () => {
  test("shows the key being generated until the backend answers", async () => {
    const step = await renderStep();
    expect(screen.getByText("Generating your key")).toBeTruthy();
    expect(generating()).toBe(true);
    await waitFor(() => expect(step.calls()).toBe(1));
    expect(step.generated).toHaveLength(0);

    step.answer(IDENTITY);
    await waitFor(() => expect(step.generated.length).toBe(1));
    expect(step.generated[0]).toEqual(IDENTITY);
    expect(step.errors).toHaveLength(0);
  });

  test("stops the spinner and reports a refused generation", async () => {
    const step = await renderStep();
    await waitFor(() => expect(step.calls()).toBe(1));

    step.answer(REFUSED);
    await waitFor(() => expect(step.errors.length).toBe(1));
    expect(step.errors[0]).toBe("Error generating key");
    await waitFor(() => expect(generating()).toBe(false));
    expect(screen.getByText("An error occurred. Please try again.")).toBeTruthy();
    expect(step.generated).toHaveLength(0);
  });
});
