import { describe, expect, test } from "bun:test";
import { testI18n } from "@/test/render";
import {
  projectFormOpts,
  toLaravelCliRequest,
  projectCreationRefinedSchema,
  Mode,
  modeOptions,
  starterKitOptions,
  authenticationOptions,
  testingFrameworkOptions,
  frameworkOptions,
  databaseOptions,
  jsPackageManagerOptions,
  queueServiceOptions,
  queueBackendOptions,
  symfonyProjectTypeOptions,
  laravelFeatureDefs,
  showsCustomRepo,
  showsVolt,
  showsAuthentication,
  showsQueueBackend,
} from "./project-creation";

const NOTE = {
  en: "The pod pins versions, it does not isolate the project's code from your machine.",
  fr: "Le pod épingle les versions, il n'isole pas le code du projet de votre machine.",
};

describe("what the creation form says of each mode", () => {
  test.each([
    ["en", "Runs in its own Podman pod", NOTE.en],
    ["fr", "Tourne dans son propre pod Podman", NOTE.fr],
  ])(
    "the Container card says in %s that its pod isolates nothing",
    async (language, runs, note) => {
      const { t } = await testI18n(language);
      const container = modeOptions(t).find((option) => option.value === Mode.container);
      expect(container?.description).toBe(`${runs}. ${note}`);
    },
  );

  test("the Native card, which has no pod, does not carry the note", async () => {
    const { t } = await testI18n();
    const native = modeOptions(t).find((option) => option.value === Mode.native);
    expect(native?.description).toBe("Runs on the PHP-FPM of its version");
  });
});

test.each(["en", "fr"])(
  "project options keep distinct, named choices and usable HTTPS documentation in %s",
  async (language) => {
    const { t } = await testI18n(language);
    const groups = [
      frameworkOptions(),
      modeOptions(t),
      databaseOptions(),
      starterKitOptions(t),
      authenticationOptions(t),
      testingFrameworkOptions(),
      jsPackageManagerOptions(t, { vpInstalled: true }),
      queueServiceOptions(t),
      queueBackendOptions("native", t),
      symfonyProjectTypeOptions(t),
    ];
    expect(groups.map((group) => group.length)).toEqual([4, 2, 4, 5, 2, 2, 4, 3, 3, 3]);
    for (const group of groups) {
      expect(new Set(group.map((option) => option.value)).size).toBe(group.length);
      expect(new Set(group.map((option) => option.label)).size).toBe(group.length);
    }
    const features = Object.values(laravelFeatureDefs(t));
    expect(features.length).toBe(6);
    for (const item of [...groups.flat(), ...features]) {
      expect(item.label.trim().length).toBeGreaterThan(0);
      if ("docUrl" in item && item.docUrl) expect(new URL(item.docUrl).protocol).toBe("https:");
    }
    for (const opt of jsPackageManagerOptions(t, { vpInstalled: false })) {
      expect(opt.disabled).toBe(true);
      expect(opt.disabledReason).toBe(t("Vite+ not installed"));
    }
    for (const opt of jsPackageManagerOptions(t, { vpInstalled: true }))
      expect(opt.disabled).toBe(false);
    expect(queueBackendOptions("horizon", t).map((opt) => opt.value)).toEqual(["valkey", "redis"]);
  },
);

test("kit, authentication and queue control dependent fields", () => {
  for (const kit of ["none", "react", "vue", "livewire", "custom"] as const) {
    expect(showsCustomRepo(kit)).toBe(kit === "custom");
    expect(showsAuthentication(kit)).toBe(["react", "vue", "livewire"].includes(kit));
    expect(showsVolt(kit, "native")).toBe(kit === "livewire");
    expect(showsVolt(kit, "workos")).toBe(false);
  }
  expect(showsQueueBackend("none")).toBe(false);
  expect(showsQueueBackend("native")).toBe(true);
  expect(showsQueueBackend("horizon")).toBe(true);
});

describe("switching frameworks keeps only active validation constraints", () => {
  const values = {
    ...projectFormOpts.defaultValues,
    directory: "sites",
    projectName: "blog",
    starterKit: "custom",
    customStarterKitRepo: "   ",
  } as const;
  for (const framework of ["laravel", "symfony", "rust", "go"] as const) {
    test(`${framework} with missing PHP and an empty custom kit`, () => {
      const result = projectCreationRefinedSchema.safeParse({ ...values, framework });
      const errors = result.error?.issues.map((issue) => issue.path.join(".")).sort() ?? [];
      expect(errors).toEqual(
        {
          laravel: ["customStarterKitRepo", "phpVersion"],
          symfony: ["phpVersion"],
          rust: [],
          go: [],
        }[framework],
      );
      for (const key of ["directory", "projectName"]) {
        expect(
          projectCreationRefinedSchema.safeParse({
            ...values,
            phpVersion: "8.4",
            customStarterKitRepo: "team/kit",
            framework,
            [key]: "",
          }).success,
        ).toBe(false);
      }
    });
  }
});

test("Laravel CLI never inherits another language's flags or an inactive custom kit", () => {
  const values = {
    ...projectFormOpts.defaultValues,
    projectName: "site",
    directory: "sites",
    phpVersion: "8.4",
    generator: "cli",
    cliStarter: "custom",
    cliPackage: "   ",
    cliAuthentication: "workos",
    cliClassComponents: true,
    cliForce: true,
    cliTeams: true,
  } as const;
  expect(projectCreationRefinedSchema.safeParse(values).success).toBe(false);
  const custom = { ...values, cliPackage: " acme/kit " };
  expect(toLaravelCliRequest(custom).php).toMatchObject({
    package: "acme/kit",
    authentication: "native",
    classComponents: false,
    teams: false,
    force: true,
  });
  for (const framework of ["rust", "go"] as const) {
    const compiled = { ...values, phpVersion: "", framework };
    expect(projectCreationRefinedSchema.safeParse(compiled).success).toBe(true);
    expect(toLaravelCliRequest(compiled)).toEqual({
      directory: "sites",
      projectName: "site",
      language: framework,
    });
  }
});

test("every PHP installer combination survives validation and form serialization", () => {
  const values = {
    ...projectFormOpts.defaultValues,
    generator: "cli",
    directory: "sites",
    projectName: "demo",
    phpVersion: "8.4",
    cliPackage: "team/kit",
  } as const;
  const requests = new Set<string>();
  for (const cliStarter of ["none", "react", "svelte", "vue", "livewire", "custom"] as const) {
    for (const cliAuthentication of ["native", "workos", "none"] as const) {
      for (const cliTeams of [false, true]) {
        for (const cliClassComponents of [false, true]) {
          for (const cliDatabase of [
            "default",
            "mysql",
            "mariadb",
            "pgsql",
            "sqlite",
            "sqlsrv",
          ] as const) {
            for (const cliTesting of ["default", "pest", "phpunit"] as const) {
              for (const cliNode of ["default", "npm", "no-node"] as const) {
                for (const cliBoost of ["default", "boost", "no-boost"] as const) {
                  for (const cliForce of [false, true]) {
                    const form = projectCreationRefinedSchema.parse({
                      ...values,
                      cliStarter,
                      cliAuthentication,
                      cliTeams,
                      cliClassComponents,
                      cliDatabase,
                      cliTesting,
                      cliNode,
                      cliBoost,
                      cliForce,
                    });
                    requests.add(JSON.stringify(toLaravelCliRequest(form)));
                  }
                }
              }
            }
          }
        }
      }
    }
  }
  // Hidden authentication, team and Livewire state must collapse into the same request.
  expect(requests.size).toBe(10368);
});
