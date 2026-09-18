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
