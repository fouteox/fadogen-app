import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import { screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { NativeBuilds } from "@/bindings";
import { useAppForm } from "@/hooks/form";
import { modeKeys } from "@/lib/query-keys";
import {
  Mode,
  projectFormOpts,
  QueueService,
  type ProjectCreationFormValues,
} from "@/lib/schemas/project-creation";
import type { DevMode } from "@/types";
import { mockPlatform } from "@/test/platform";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { LaravelFeaturesSection } from "./laravel-features-section";

/** What the metadata serves on Windows: a Redis, and none of the three. */
const WINDOWS: NativeBuilds = { valkey: false, typesense: false, garage: false };
/** What it serves on macOS: every build. */
const MACOS: NativeBuilds = { valkey: true, typesense: true, garage: true };

const BARE = / has no native build on this system\.$/;
const WAY_BACK = {
  en: [
    "Valkey has no native build on this system: the project comes back native on Redis, and the keys of its cache stay in the pod.",
    "Typesense has no native build on this system: it runs in the project's pod and does not come back.",
    "Garage has no native build on this system: it runs in the project's pod and does not come back.",
  ],
  fr: [
    "Valkey n'a pas de version native sur ce système : le projet revient au natif sur Redis, et les clés de son cache restent dans le pod.",
    "Typesense n'a pas de version native sur ce système : il tourne dans le pod du projet et ne revient pas.",
    "Garage n'a pas de version native sur ce système : il tourne dans le pod du projet et ne revient pas.",
  ],
};

// The name the host goes by. The facts below never follow it, which is the
// point: a test may name one platform and serve the metadata of another.
let restorePlatform = () => {};

beforeEach(() => {
  restorePlatform = mockPlatform("macos");
});

afterEach(() => {
  restorePlatform();
  // The mock runtime is global: left standing, it would answer the next
  // test's commands.
  clearMocks();
});

/** The section inside the form the creation page builds, a queue chosen so its backend shows. */
function Harness({ mode }: { mode: DevMode }) {
  // Typed as the form's own values: a literal would narrow the fields it
  // sets, and the section takes the form of the whole schema.
  const defaultValues: ProjectCreationFormValues = {
    ...projectFormOpts.defaultValues,
    mode,
    queueService: QueueService.native,
  };
  const form = useAppForm({
    ...projectFormOpts,
    defaultValues,
  });
  return <LaravelFeaturesSection form={form} />;
}

/** `builds` is what the backend answers, or the error its read ends on. */
async function renderSection(mode: DevMode, builds: NativeBuilds | Error, language = "en") {
  mockIPC((cmd) => {
    if (cmd !== "get_native_builds") return null;
    if (builds instanceof Error) throw builds;
    return builds;
  });
  const client = testQueryClient();
  if (!(builds instanceof Error)) client.setQueryData(modeKeys.nativeBuilds(), builds);
  await renderWithProviders(<Harness mode={mode} />, { language, client });
  return client;
}

describe("what the creation form says of a service with no native build", () => {
  test.each(["en", "fr"] as const)(
    "a container creation reads in %s what its way back will say, one card per service",
    async (language) => {
      await renderSection(Mode.container, WINDOWS, language);
      for (const text of WAY_BACK[language]) {
        expect(screen.getByText(text)).toBeTruthy();
      }
    },
  );

  test("a native creation reads the bare fact on the same three cards", async () => {
    await renderSection(Mode.native, WINDOWS);
    expect(screen.getAllByText(BARE).map((node) => node.textContent)).toEqual([
      "Valkey has no native build on this system.",
      "Typesense has no native build on this system.",
      "Garage has no native build on this system.",
    ]);
  });

  test.each([Mode.native, Mode.container])(
    "a platform that serves every build adds nothing to a %s creation",
    async (mode) => {
      await renderSection(mode, MACOS);
      expect(screen.getByText("Valkey")).toBeTruthy();
      expect(screen.queryByText(/has no native build on this system/)).toBeNull();
    },
  );

  test("the metadata decides, never the name of the platform", async () => {
    mockPlatform("windows");
    await renderSection(Mode.container, MACOS);
    expect(screen.queryByText(/has no native build on this system/)).toBeNull();
  });

  test("no card is closed by a missing build: the choice stays the developer's", async () => {
    await renderSection(Mode.container, WINDOWS);
    for (const control of screen.getAllByRole("checkbox")) {
      expect(control.hasAttribute("disabled")).toBe(false);
    }
  });

  test("facts read over IPC reach the cards once they land", async () => {
    mockIPC((cmd) => (cmd === "get_native_builds" ? WINDOWS : null));
    await renderWithProviders(<Harness mode={Mode.container} />, { client: testQueryClient() });
    await waitFor(() => expect(screen.getByText(WAY_BACK.en[1])).toBeTruthy());
  });

  test("a read that fails warns of nothing and leaves the form whole", async () => {
    const client = await renderSection(Mode.container, new Error("metadata unavailable"));
    // The refusal lands outside any event handler: wait for the read to
    // have ended on it before reading the silence.
    await waitFor(() =>
      expect(client.getQueryState(modeKeys.nativeBuilds())?.status).toBe("error"),
    );
    expect(screen.getByText("Valkey")).toBeTruthy();
    expect(screen.queryByText(/has no native build on this system/)).toBeNull();
  });
});
