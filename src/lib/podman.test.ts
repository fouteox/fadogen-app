import { describe, expect, test } from "bun:test";
import { testI18n } from "@/test/render";
import { DEV_MODE, type HostWarning, type PodmanStatus } from "@/types";
import {
  announcesLinger,
  containerModeCommand,
  containerModeNextStep,
  containerModeUnavailableReason,
  hostWarningNotice,
  shownMachineState,
} from "./podman";

const LINGER: HostWarning = {
  kind: "lingerDisabled",
  command: "sudo loginctl enable-linger 'admin'",
  stderr: "Could not enable linger: refused",
};

const NETWORK_ONLINE: HostWarning = {
  kind: "networkOnlineInactive",
  command:
    "sudo mkdir -p /etc/systemd/system/user@$(id -u).service.d\nsudo systemctl start network-online.target",
  state: "inactive",
};

const USER_MODE_NETWORKING: HostWarning = {
  kind: "userModeNetworkingOff",
  command: "podman machine stop\npodman machine set --user-mode-networking\npodman machine start",
};

const DRIVES_OVER_9P: HostWarning = {
  kind: "drivesOver9p",
  file: "%USERPROFILE%\\.wslconfig",
  setting: "[wsl2]\nvirtiofs=true",
  command: "wsl --shutdown\npodman machine start",
};

describe("the Machine state the dashboard shows", () => {
  test("is the polled state on a host that has a Machine", () => {
    expect(shownMachineState({ hasMachine: true, machine: "stopped" }, null)).toBe("stopped");
  });

  test("lets a reconciliation phase win over the polled state", () => {
    expect(shownMachineState({ hasMachine: true, machine: "absent" }, "creating")).toBe("creating");
  });

  test("stays unknown while the Machine could not be observed", () => {
    expect(shownMachineState({ hasMachine: true, machine: null }, null)).toBeNull();
  });

  test("is nothing on a host without a Machine", () => {
    expect(shownMachineState({ hasMachine: false, machine: null }, null)).toBeNull();
  });

  test("is nothing on a host without a Machine, whatever phase an event claims", () => {
    expect(shownMachineState({ hasMachine: false, machine: null }, "starting")).toBeNull();
  });

  test("is nothing before the first status lands", () => {
    expect(shownMachineState(null, "starting")).toBeNull();
  });
});

describe("what a host warning says", () => {
  test.each([
    ["en", "your pods stop when you log out"],
    ["fr", "vos pods s'arrêtent à votre déconnexion"],
  ])("a refused linger names the consequence in %s", async (language, fragment) => {
    const i18n = await testI18n(language);
    const notice = hostWarningNotice(i18n.t.bind(i18n), LINGER);
    expect(notice.message).toContain(fragment);
  });

  test("a refused linger carries the command to run and what the refusal said", async () => {
    const i18n = await testI18n("en");
    const notice = hostWarningNotice(i18n.t.bind(i18n), LINGER);
    expect(notice.command).toBe(LINGER.command);
    expect(notice.detail).toBe(LINGER.stderr);
  });

  test("a refusal that said nothing shows no detail", async () => {
    const i18n = await testI18n("en");
    const notice = hostWarningNotice(i18n.t.bind(i18n), { ...LINGER, stderr: "" });
    expect(notice.detail).toBeNull();
  });

  test.each([
    ["en", "starts 90 seconds late"],
    ["fr", "démarre avec 90 secondes de retard"],
  ])("an inactive network target names the delay in %s", async (language, fragment) => {
    const i18n = await testI18n(language);
    const notice = hostWarningNotice(i18n.t.bind(i18n), NETWORK_ONLINE);
    expect(notice.message).toContain(fragment);
  });

  test("an inactive network target says the state it was read in and carries the repair", async () => {
    const i18n = await testI18n("en");
    const notice = hostWarningNotice(i18n.t.bind(i18n), { ...NETWORK_ONLINE, state: "failed" });
    expect(notice.message).toContain("network-online.target is failed");
    expect(notice.command).toBe(NETWORK_ONLINE.command);
    expect(notice.detail).toBeNull();
  });

  test.each([
    ["en", "without user-mode networking"],
    ["fr", "sans le mode réseau utilisateur"],
  ])("a Machine without user-mode networking names the mode in %s", async (language, fragment) => {
    const i18n = await testI18n(language);
    const notice = hostWarningNotice(i18n.t.bind(i18n), USER_MODE_NETWORKING);
    expect(notice.message).toContain(fragment);
  });

  test.each([
    ["en", "stops every container"],
    ["fr", "arrête tous les conteneurs"],
  ])("it says in %s what the gesture left to the user costs", async (language, fragment) => {
    const i18n = await testI18n(language);
    const notice = hostWarningNotice(i18n.t.bind(i18n), USER_MODE_NETWORKING);
    expect(notice.message).toContain(fragment);
  });

  test("a Machine without user-mode networking carries the commands and no detail", async () => {
    const i18n = await testI18n("en");
    const notice = hostWarningNotice(i18n.t.bind(i18n), USER_MODE_NETWORKING);
    expect(notice.setting).toBeNull();
    expect(notice.command).toBe(USER_MODE_NETWORKING.command);
    expect(notice.detail).toBeNull();
  });

  test.each([
    ["en", "over 9p, the default of WSL", "calls experimental"],
    ["fr", "par 9p, le transport par défaut de WSL", "qualifie d'expérimental"],
  ])(
    "drives over 9p name the transport and what Microsoft says of the setting in %s",
    async (language, transport, experimental) => {
      const i18n = await testI18n(language);
      const notice = hostWarningNotice(i18n.t.bind(i18n), DRIVES_OVER_9P);
      expect(notice.message).toContain(transport);
      expect(notice.message).toContain(experimental);
    },
  );

  test.each([
    ["en", "stops every WSL distribution of yours"],
    ["fr", "arrête toutes vos distributions WSL"],
  ])("drives over 9p say in %s what the shutdown costs", async (language, fragment) => {
    const i18n = await testI18n(language);
    const notice = hostWarningNotice(i18n.t.bind(i18n), DRIVES_OVER_9P);
    expect(notice.message).toContain(fragment);
  });

  test("drives over 9p name the file, carry the setting, then the commands that apply it", async () => {
    const i18n = await testI18n("en");
    const notice = hostWarningNotice(i18n.t.bind(i18n), DRIVES_OVER_9P);
    expect(notice.message).toContain("put these lines in %USERPROFILE%\\.wslconfig");
    expect(notice.setting).toBe(DRIVES_OVER_9P.setting);
    expect(notice.command).toBe(DRIVES_OVER_9P.command);
    expect(notice.detail).toBeNull();
  });
});

describe("announcing the linger before a first switch", () => {
  test("is owed on a host that runs the Engine itself, with the data notice", () => {
    expect(announcesLinger({ hasMachine: false }, DEV_MODE.CONTAINER, true)).toBe(true);
  });

  test("is never owed on a host that has a Machine", () => {
    expect(announcesLinger({ hasMachine: true }, DEV_MODE.CONTAINER, true)).toBe(false);
  });

  test("goes with the data notice, not with every later passage", () => {
    expect(announcesLinger({ hasMachine: false }, DEV_MODE.CONTAINER, false)).toBe(false);
  });

  test("is never owed on the way back to the Native mode", () => {
    expect(announcesLinger({ hasMachine: false }, DEV_MODE.NATIVE, true)).toBe(false);
  });

  test("is not owed before the first status lands", () => {
    expect(announcesLinger(null, DEV_MODE.CONTAINER, true)).toBe(false);
  });
});

describe("the next step of an unavailable Engine", () => {
  const engine = (unavailableReason: PodmanStatus["unavailableReason"]): PodmanStatus => ({
    installed: unavailableReason !== "podmanNotInstalled",
    version: unavailableReason === "podmanTooOld" ? "5.3.2" : null,
    minimumVersion: "5.4",
    platformSupported: true,
    probeError: null,
    wslCommand: unavailableReason === "wslUnavailable" ? "wsl --install --no-distribution" : null,
    unavailableReason,
  });

  test("names Homebrew on a host that has a Machine", async () => {
    const { t } = await testI18n("en");
    for (const reason of ["podmanNotInstalled", "podmanTooOld"] as const) {
      const step = containerModeNextStep(t, engine(reason), { hasMachine: true });
      expect(step).toContain("brew");
      expect(step).toContain("5.4");
    }
  });

  test("names the package manager of the distribution on a host that runs the Engine itself", async () => {
    const { t } = await testI18n("en");
    for (const reason of ["podmanNotInstalled", "podmanTooOld"] as const) {
      const step = containerModeNextStep(t, engine(reason), { hasMachine: false });
      expect(step).not.toContain("brew");
      expect(step).toContain("package manager of your distribution");
      expect(step).toContain("5.4");
    }
  });

  test("is absent when the Engine is available", async () => {
    const { t } = await testI18n("en");
    expect(containerModeNextStep(t, engine(null), { hasMachine: false })).toBeNull();
  });

  test("says of a missing WSL that it is WSL, and never that Podman is missing", async () => {
    const { t } = await testI18n("en");
    const reason = containerModeUnavailableReason(t, engine("wslUnavailable"));
    expect(reason).toContain("WSL 2");
    expect(reason).not.toBe(containerModeUnavailableReason(t, engine("podmanNotInstalled")));
  });

  test("leaves the WSL command to the user, with the rights it asks for", async () => {
    const { t } = await testI18n("en");
    const step = containerModeNextStep(t, engine("wslUnavailable"), { hasMachine: true });
    expect(step).toContain("never installs WSL");
    expect(step).toContain("administrator");
    expect(containerModeCommand(engine("wslUnavailable"))).toBe("wsl --install --no-distribution");
  });

  test("sends a WSL that did not answer to `wsl --status`, never to Podman", async () => {
    const { t } = await testI18n("en");
    const status = { ...engine("wslProbeFailed"), probeError: "timed out" };
    expect(containerModeUnavailableReason(t, status)).toBe("WSL could not be probed: timed out");
    const step = containerModeNextStep(t, status, { hasMachine: true });
    expect(step).toContain("wsl --status");
    expect(step).not.toContain("podman");
  });

  test("sends a missing generator to the package of the distribution, with the floor", async () => {
    const { t } = await testI18n("en");
    const status = { ...engine("quadletGeneratorMissing"), version: "6.0.2" };
    expect(containerModeUnavailableReason(t, status)).toBe(
      "systemd does not find the Quadlet generator of Podman",
    );
    const step = containerModeNextStep(t, status, { hasMachine: false });
    expect(step).toContain("package manager of your distribution");
    expect(step).toContain("5.4");
  });

  test("gives the question a silent systemd left unanswered, and never blames Podman", async () => {
    const { t } = await testI18n("en");
    const status = { ...engine("userSystemdUnavailable"), probeError: "no bus" };
    const reason = containerModeUnavailableReason(t, status);
    expect(reason).toBe("The systemd of your session does not answer: no bus");
    const step = containerModeNextStep(t, status, { hasMachine: false });
    expect(step).toContain("systemctl --user show");
    expect(step).not.toContain("Podman");
  });

  test("hands out a command for a missing WSL alone", () => {
    for (const reason of [
      null,
      "platformUnsupported",
      "podmanNotInstalled",
      "podmanTooOld",
      "userSystemdUnavailable",
      "quadletGeneratorMissing",
      "wslProbeFailed",
      "probeFailed",
    ] as const) {
      expect(containerModeCommand({ ...engine(reason), wslCommand: "wsl --update" })).toBeNull();
    }
  });
});
