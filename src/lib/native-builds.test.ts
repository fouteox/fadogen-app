import { describe, expect, test } from "bun:test";
import type { NativeBuilds } from "@/bindings";
import { MACOS_BUILDS, WINDOWS_BUILDS } from "@/test/platform";
import { testI18n } from "@/test/render";
import { DEV_MODE } from "@/types";
import { nativeBuildWarning, nativeServiceHost } from "./native-builds";

describe("what a creation form says of a service with no native build", () => {
  test("a platform that serves every build says nothing, in either mode", async () => {
    const { t } = await testI18n();
    for (const service of ["valkey", "typesense", "garage"] as const) {
      expect(nativeBuildWarning(t, MACOS_BUILDS, service, DEV_MODE.NATIVE)).toBeUndefined();
      expect(nativeBuildWarning(t, MACOS_BUILDS, service, DEV_MODE.CONTAINER)).toBeUndefined();
    }
  });

  test("facts that were not read yet, or could not be, are not a warning", async () => {
    const { t } = await testI18n();
    expect(nativeBuildWarning(t, undefined, "valkey", DEV_MODE.CONTAINER)).toBeUndefined();
  });

  test.each([
    ["en", "Typesense has no native build on this system."],
    ["fr", "Typesense n'a pas de version native sur ce système."],
  ])("a native project reads in %s the bare fact", async (language, text) => {
    const { t } = await testI18n(language);
    expect(nativeBuildWarning(t, WINDOWS_BUILDS, "typesense", DEV_MODE.NATIVE)).toBe(text);
  });

  test.each([
    [
      "en",
      "Garage has no native build on this system: it runs in the project's pod and does not come back.",
    ],
    [
      "fr",
      "Garage n'a pas de version native sur ce système : il tourne dans le pod du projet et ne revient pas.",
    ],
  ])(
    "a container project reads in %s the sentence its way back will say of a shared service",
    async (language, text) => {
      const { t } = await testI18n(language);
      expect(nativeBuildWarning(t, WINDOWS_BUILDS, "garage", DEV_MODE.CONTAINER)).toBe(text);
    },
  );

  test.each([
    [
      "en",
      "Valkey has no native build on this system: the keys of its cache stay in the pod when the project comes back native.",
    ],
    [
      "fr",
      "Valkey n'a pas de version native sur ce système : les clés de son cache restent dans le pod quand le projet revient au natif.",
    ],
  ])(
    "a container project reads in %s that the keys of its Valkey stay behind",
    async (language, text) => {
      const { t } = await testI18n(language);
      expect(nativeBuildWarning(t, WINDOWS_BUILDS, "valkey", DEV_MODE.CONTAINER)).toBe(text);
    },
  );

  test("one missing build warns of that service alone", async () => {
    const { t } = await testI18n();
    const builds: NativeBuilds = { ...MACOS_BUILDS, garage: false };
    expect(nativeBuildWarning(t, builds, "typesense", DEV_MODE.CONTAINER)).toBeUndefined();
    expect(nativeBuildWarning(t, builds, "garage", DEV_MODE.CONTAINER)).toBeDefined();
  });
});

describe("where the page of a shared service says it runs", () => {
  test("natively, where the platform serves its build", () => {
    expect(nativeServiceHost(MACOS_BUILDS, "typesense")).toBe("native");
    expect(nativeServiceHost(MACOS_BUILDS, "garage")).toBe("native");
  });

  test("in the pods, where the platform serves none", () => {
    expect(nativeServiceHost(WINDOWS_BUILDS, "typesense")).toBe("pod");
    expect(nativeServiceHost(WINDOWS_BUILDS, "garage")).toBe("pod");
  });

  test("nowhere yet, while the facts are unread or could not be read", () => {
    expect(nativeServiceHost(undefined, "typesense")).toBe("unread");
    expect(nativeServiceHost(undefined, "garage")).toBe("unread");
  });

  test("from the build of that service alone", () => {
    const builds: NativeBuilds = { ...MACOS_BUILDS, garage: false };
    expect(nativeServiceHost(builds, "typesense")).toBe("native");
    expect(nativeServiceHost(builds, "garage")).toBe("pod");
  });
});
