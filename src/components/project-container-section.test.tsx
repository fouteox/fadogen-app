import { describe, expect, test } from "bun:test";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createInstance } from "i18next";
import { I18nextProvider } from "react-i18next";
import { renderToStaticMarkup } from "react-dom/server";
import { modeKeys } from "@/lib/query-keys";
import { DEV_MODE, type DevMode, type ModeStatus, type UnitRole, type UnitStatus } from "@/types";
import en from "@/i18n/locales/en/translation.json";
import fr from "@/i18n/locales/fr/translation.json";
import { ProjectContainerSection } from "./project-container-section";

const PROJECT_ID = "11112222-3333-4444-5555-666677778888";
const IDENTITY = "a1b2c3d4";

/** One observed Unit of `identity`, active and meant to be. */
function unit(
  name: string,
  role: UnitRole,
  identity = IDENTITY,
  overrides: Partial<UnitStatus> = {},
): UnitStatus {
  return { name, active: true, desiredActive: true, project: { identity, role }, ...overrides };
}

/** A mode status whose observation is exactly `units`. */
function status(units: UnitStatus[] | null): ModeStatus {
  return {
    hasContainerProjects: true,
    podman: {
      installed: true,
      version: "6.0.2",
      minimumVersion: "5.4",
      platformSupported: true,
      probeError: null,
      unavailableReason: null,
    },
    machine: units === null ? "stopped" : "running",
    units,
    caddyRunning: true,
    startupReconciliationError: null,
    imagePullProgress: null,
  };
}

/**
 * The section as the page mounts it: the observation and the recorded state
 * are seeded into the query cache, the same place the hooks read them from,
 * with fetching disabled so nothing reaches the backend.
 */
async function renderSection({
  units = null,
  recorded = { switchedOn: true, identity: IDENTITY },
  mode = DEV_MODE.CONTAINER,
  language = "en",
}: {
  units?: UnitStatus[] | null;
  recorded?: { switchedOn: boolean; identity: string } | null;
  mode?: DevMode;
  language?: string;
} = {}) {
  const i18n = createInstance();
  await i18n.init({
    lng: language,
    fallbackLng: "en",
    keySeparator: false,
    nsSeparator: false,
    resources: { en: { translation: en }, fr: { translation: fr } },
  });
  const client = new QueryClient({ defaultOptions: { queries: { enabled: false } } });
  client.setQueryData(modeKeys.status(), status(units));
  client.setQueryData(modeKeys.projectContainerState(PROJECT_ID), recorded);
  try {
    return renderToStaticMarkup(
      <I18nextProvider i18n={i18n}>
        <QueryClientProvider client={client}>
          <ProjectContainerSection projectId={PROJECT_ID} mode={mode} octane={false} />
        </QueryClientProvider>
      </I18nextProvider>,
    );
  } finally {
    client.clear();
  }
}

/** The rows of the section, in order, by their label. */
function rows(html: string): string[] {
  return [...html.matchAll(/class="truncate text-sm">([^<]*)</g)].map(([, label]) => label);
}

/**
 * The log buttons of the section, each `true` when it is offered. The word
 * `disabled` also travels inside the Tailwind classes, so only the rendered
 * attribute counts.
 */
function logButtons(html: string): boolean[] {
  return [...html.matchAll(/<button[^>]*data-base-ui-tooltip-trigger[^>]*>/g)].map(
    ([button]) => !button.includes(' disabled=""'),
  );
}

describe("the Units a project's page lists", () => {
  test.each([
    ["en", ["PHP", "Database", "Cache"]],
    ["fr", ["PHP", "Base de données", "Cache"]],
  ])("names the pod's members in %s", async (language, expected) => {
    const html = await renderSection({
      units: [
        unit("fadogen-app-pod.service", "pod"),
        unit("fadogen-app-php.service", "php"),
        unit("fadogen-app-db.service", "database"),
        unit("fadogen-app-cache.service", "cache"),
      ],
      language,
    });
    expect(rows(html)).toEqual(expected);
  });

  test("lists PHP alone for a project with neither database nor cache", async () => {
    const html = await renderSection({
      units: [unit("fadogen-app-pod.service", "pod"), unit("fadogen-app-php.service", "php")],
    });
    expect(rows(html)).toEqual(["PHP"]);
  });

  test("shows no member of another project", async () => {
    const html = await renderSection({
      units: [
        unit("fadogen-app-pod.service", "pod"),
        unit("fadogen-other-pod.service", "pod", "e5f6a7b8"),
        unit("fadogen-other-php.service", "php", "e5f6a7b8"),
      ],
    });
    expect(rows(html)).toEqual([]);
  });

  test("keeps the pod row and its switch while the Machine observes nothing", async () => {
    // A stopped Machine takes the states away, never the control: the
    // developer can still switch the project off.
    const html = await renderSection({ units: null });
    expect(html).toContain(">Pod<");
    expect(rows(html)).toEqual([]);
    expect(html).toContain('aria-checked="true"');
  });
});

describe("how a project's page paints its Units", () => {
  test("a member that failed under a running pod is destructive", async () => {
    const html = await renderSection({
      units: [
        unit("fadogen-app-pod.service", "pod"),
        unit("fadogen-app-php.service", "php", IDENTITY, { active: false }),
      ],
    });
    expect(html).toContain("bg-destructive");
    expect(html).toContain("Inactive");
  });

  test("a pod switched off on purpose, and its members, stay neutral", async () => {
    // The desired state is what tells a deliberate off from a failure: a
    // switched-off project must not read as three red dots (review of
    // PR #63).
    const off = { active: false, desiredActive: false };
    const html = await renderSection({
      units: [
        unit("fadogen-app-pod.service", "pod", IDENTITY, off),
        unit("fadogen-app-php.service", "php", IDENTITY, off),
        unit("fadogen-app-cache.service", "cache", IDENTITY, off),
      ],
      recorded: { switchedOn: false, identity: IDENTITY },
    });
    expect(html).not.toContain("bg-destructive");
    expect(html).toContain("bg-muted-foreground/50");
  });

  test("a running Unit pulses", async () => {
    const html = await renderSection({ units: [unit("fadogen-app-pod.service", "pod")] });
    expect(html).toContain("animate-pulse-indicator");
  });
});

describe("reaching a journal from a project's page", () => {
  test("offers the journal of every observed Unit, the pod included", async () => {
    const html = await renderSection({
      units: [unit("fadogen-app-pod.service", "pod"), unit("fadogen-app-php.service", "php")],
    });
    expect(logButtons(html)).toEqual([true, true]);
  });

  test("offers no journal while nothing is observed", async () => {
    // A stopped Machine has no journal to read: the button says so instead
    // of opening a panel that can only fail.
    expect(logButtons(await renderSection({ units: null }))).toEqual([false]);
  });

  test("offers no journal to a project that never deposited", async () => {
    // Including a reference copy pinned to a deleted project's identity:
    // the ghost's journal belongs to the ghost (review of PR #63).
    const html = await renderSection({
      units: [unit("fadogen-app-pod.service", "pod", "deadbeef")],
      recorded: null,
    });
    expect(rows(html)).toEqual([]);
    expect(logButtons(html)).toEqual([false]);
  });
});

describe("where the section applies", () => {
  test("a native project has no container section at all", async () => {
    // The pod belongs to a container project alone (ADR 0025).
    const html = await renderSection({
      units: [unit("fadogen-app-pod.service", "pod")],
      mode: DEV_MODE.NATIVE,
    });
    expect(html).toBe("");
  });
});
