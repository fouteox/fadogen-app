import { afterEach, describe, expect, test } from "bun:test";
import { cleanup, screen } from "@testing-library/react";
import { renderWithProviders } from "@/test/render";
import { DEV_MODE, type DevMode, type NativeSwitchPlan } from "@/types";
import { EMPTY_NATIVE_PLAN } from "@/lib/native-plan";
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
  plan: NativeSwitchPlan = EMPTY_NATIVE_PLAN,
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

describe("the return to a database other projects write to", () => {
  test.each([
    ["en", /The database laravel of MariaDB is also the one of blog, l'atelier: .*keeps a backup/],
    [
      "fr",
      /La base laravel de MariaDB est aussi celle de blog, l'atelier : .*garde une sauvegarde/,
    ],
  ])("names in %s who loses what it holds", async (language, text) => {
    await renderDialog(
      { target: DEV_MODE.NATIVE, showDataNotice: false, announcesLinger: false },
      language,
      {
        ...EMPTY_NATIVE_PLAN,
        warnings: [
          {
            kind: "sharedDatabase",
            service: "mariadb",
            database: "laravel",
            projects: ["blog", "l'atelier"],
          },
        ],
      },
    );
    expect(screen.getByText(text)).toBeTruthy();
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
        ...EMPTY_NATIVE_PLAN,
        warnings: [{ kind: "memberNeverFilled", service: "mariadb" }],
      },
    );
    expect(screen.getByText(text)).toBeTruthy();
  });
});

describe("what a platform with no native build costs a project", () => {
  /** The plan of a project whose pod runs Valkey, Typesense and Garage on Windows. */
  const plan: NativeSwitchPlan = {
    ...EMPTY_NATIVE_PLAN,
    installs: [{ serviceType: "redis", major: "8", port: 6379 }],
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

describe("the PHP line of a project coming back native", () => {
  test("a version this system serves is installed first, under the same confirmation", async () => {
    await renderDialog(
      { target: DEV_MODE.NATIVE, showDataNotice: false, announcesLinger: false },
      "en",
      {
        ...EMPTY_NATIVE_PLAN,
        phpInstall: "8.5",
        installs: [{ serviceType: "mariadb", major: "12", port: 3306 }],
      },
    );
    const items = screen.getAllByRole("listitem").map((item) => item.textContent);
    expect(items).toEqual(["PHP 8.5", "MariaDB 12, on port 3306"]);
    expect(screen.getByRole("button", { name: "Install and switch" })).toBeTruthy();
  });

  test("a PHP version alone is announced without naming a database or a cache", async () => {
    await renderDialog(
      { target: DEV_MODE.NATIVE, showDataNotice: false, announcesLinger: false },
      "en",
      { ...EMPTY_NATIVE_PLAN, phpInstall: "8.6" },
    );
    expect(
      screen.getByText(
        "Here is what this machine needs before it serves this project natively; nothing is installed or written until you confirm.",
      ),
    ).toBeTruthy();
    const items = screen.getAllByRole("listitem").map((item) => item.textContent);
    expect(items).toEqual(["PHP 8.6"]);
  });

  /** A way back refused for PHP 9.0, whose plan would otherwise move a port. */
  const blocked: NativeSwitchPlan = {
    ...EMPTY_NATIVE_PLAN,
    envWrites: [{ key: "DB_PORT", value: "3307", port: 3307 }],
    blocked: { kind: "phpUnavailable", version: "9.0" },
  };

  /** A way back refused for PHP 8.1, listed past its end of life. */
  const endOfLife: NativeSwitchPlan = {
    ...EMPTY_NATIVE_PLAN,
    envWrites: [{ key: "DB_PORT", value: "3307", port: 3307 }],
    blocked: { kind: "phpEndOfLife", version: "8.1" },
  };

  test.each([
    [
      "en",
      blocked,
      /PHP 9.0 has no native build on this system yet: the project stays in the Container mode until one is published/,
      "Switch to Native mode",
    ],
    [
      "fr",
      blocked,
      /PHP 9.0 n'a pas encore de version native sur ce système : le projet reste en mode conteneur/,
      "Basculer en mode natif",
    ],
    [
      "en",
      endOfLife,
      /PHP 8.1 is past its end of life and has no native build to install: move the project to a supported PHP version/,
      "Switch to Native mode",
    ],
    [
      "fr",
      endOfLife,
      /PHP 8.1 est en fin de vie et n'a plus de version native à installer : passez le projet sur une version de PHP maintenue/,
      "Basculer en mode natif",
    ],
  ])(
    "a version this system installs no build of refuses the switch, in %s",
    async (language, refusedPlan, text, confirm) => {
      await renderDialog(
        { target: DEV_MODE.NATIVE, showDataNotice: false, announcesLinger: false },
        language,
        refusedPlan,
      );
      expect(screen.getByText(text)).toBeTruthy();
      // Nothing the refused plan would do is offered.
      expect(screen.queryAllByRole("listitem").length).toBe(0);
      expect(screen.getByRole("button", { name: confirm }).hasAttribute("disabled")).toBe(true);
    },
  );

  test("the way in announces the refusal and still switches", async () => {
    await renderDialog(
      { target: DEV_MODE.CONTAINER, showDataNotice: false, announcesLinger: false },
      "en",
      blocked,
    );
    expect(
      screen.getByText(/PHP 9.0 has no native build on this system yet/).textContent,
    ).toBeTruthy();
    expect(
      screen.getByRole("button", { name: "Switch to Container mode" }).hasAttribute("disabled"),
    ).toBe(false);
  });
});
