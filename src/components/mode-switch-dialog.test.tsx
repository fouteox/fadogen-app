import { afterEach, describe, expect, test } from "bun:test";
import { cleanup, screen } from "@testing-library/react";
import { renderWithProviders } from "@/test/render";
import { DEV_MODE, type DevMode, type NativeSwitchPlan } from "@/types";
import { ModeSwitchDialog } from "./mode-switch-dialog";

afterEach(cleanup);

const LINGER = {
  en: /turns on lingering for your user/,
  fr: /active le linger de votre utilisateur/,
};

/** The dialog as a project's page opens it, with nothing the plan asks for. */
function renderDialog(
  props: { target: DevMode; showDataNotice: boolean; announcesLinger: boolean },
  language = "en",
  plan: NativeSwitchPlan = { installs: [], envWrites: [], warnings: [] },
) {
  return renderWithProviders(
    <ModeSwitchDialog
      open
      plan={plan}
      busy={false}
      onConfirm={() => {}}
      onCancel={() => {}}
      {...props}
    />,
    { language },
  );
}

describe("the linger announcement of a first switch", () => {
  test.each([
    ["en", LINGER.en],
    ["fr", LINGER.fr],
  ])("says in %s that the setting is turned on and outlives Fadogen", async (language, text) => {
    await renderDialog(
      { target: DEV_MODE.CONTAINER, showDataNotice: true, announcesLinger: true },
      language,
    );
    expect(screen.getByText(text)).toBeTruthy();
  });

  test("is not shown on a host that has a Machine", async () => {
    await renderDialog({
      target: DEV_MODE.CONTAINER,
      showDataNotice: true,
      announcesLinger: false,
    });
    expect(screen.getByText("Each mode keeps its own data")).toBeTruthy();
    expect(screen.queryByText(LINGER.en)).toBeNull();
  });
});

describe("the return of a member that never received its data", () => {
  test.each([
    ["en", /The data of MariaDB never reached the pod: the project comes back without copying it/],
    [
      "fr",
      /Les données de MariaDB n'ont jamais atteint le pod : le projet revient sans les copier/,
    ],
  ])("is announced in %s by the plan the developer validates", async (language, text) => {
    await renderDialog(
      { target: DEV_MODE.NATIVE, showDataNotice: false, announcesLinger: false },
      language,
      {
        installs: [],
        envWrites: [],
        warnings: [{ kind: "memberNeverFilled", service: "mariadb" }],
      },
    );
    expect(screen.getByText(text)).toBeTruthy();
  });
});

describe("what a platform with no native build costs a project", () => {
  /** The plan of a project whose pod runs Valkey, Typesense and Garage on Windows. */
  const plan: NativeSwitchPlan = {
    installs: [{ serviceType: "redis", major: "8", port: 6379 }],
    envWrites: [],
    warnings: [
      {
        kind: "cacheNotCopied",
        podService: "valkey",
        podMajor: "9",
        nativeService: "redis",
        nativeMajor: "8",
      },
      { kind: "sharedServiceUnavailable", service: "typesense" },
      { kind: "sharedServiceUnavailable", service: "garage" },
    ],
  };

  const TEXTS = {
    en: [
      /The pod runs Valkey 9 and the project comes back on Redis 8: the keys of its cache stay in the pod/,
      /Typesense has no native build on this system: it runs in the project's pod and does not come back/,
      /Garage has no native build on this system: it runs in the project's pod and does not come back/,
    ],
    fr: [
      /Le pod fait tourner Valkey 9 et le projet revient sur Redis 8 : les clés de son cache restent dans le pod/,
      /Typesense n'a pas de version native sur ce système : il tourne dans le pod du projet et ne revient pas/,
      /Garage n'a pas de version native sur ce système : il tourne dans le pod du projet et ne revient pas/,
    ],
  };

  test.each([
    ["en", DEV_MODE.NATIVE],
    ["fr", DEV_MODE.NATIVE],
    ["en", DEV_MODE.CONTAINER],
    ["fr", DEV_MODE.CONTAINER],
  ] as const)("is said in %s by the gesture towards %s", async (language, target) => {
    await renderDialog({ target, showDataNotice: false, announcesLinger: false }, language, plan);
    for (const text of TEXTS[language]) {
      expect(screen.getByText(text)).toBeTruthy();
    }
  });

  test("blocks neither direction: the gesture stays one click away", async () => {
    await renderDialog(
      { target: DEV_MODE.CONTAINER, showDataNotice: false, announcesLinger: false },
      "en",
      plan,
    );
    const confirm = screen.getByRole("button", { name: "Switch to Container mode" });
    expect(confirm.hasAttribute("disabled")).toBe(false);
  });
});
