import type { OutdatedDatastoreChoices, Request_Deserialize } from "@/bindings";
import { extensionDefaults, extensionSchema, laravelExtensions } from "./laravel-extensions";
import { z } from "zod/v4";
import { formOptions } from "@tanstack/react-form";
import type { TFunction } from "i18next";
import type { OptionCardOption } from "@/components/composed/option-card";
import { containerModeNote } from "@/lib/container-mode";

// --- Enums ---

const frameworkEnum = z.enum(["laravel", "symfony", "rust", "go"]);
const databaseTypeEnum = z.enum(["sqlite", "mysql", "mariadb", "postgresql"]);
const laravelStarterKitEnum = z.enum(["none", "react", "vue", "livewire", "custom"]);
const authenticationEnum = z.enum(["native", "workos"]);
const testingFrameworkEnum = z.enum(["pest", "phpunit"]);
const jsPackageManagerEnum = z.enum(["bun", "npm", "pnpm", "yarn"]);
const queueServiceEnum = z.enum(["none", "horizon", "native"]);
const queueBackendEnum = z.enum(["valkey", "redis", "database"]);
const symfonyProjectTypeEnum = z.enum(["webapp", "api", "microservice"]);
const modeEnum = z.enum(["native", "container"]);

// Enum value accessors (each is both a value and a type)
export const Framework = frameworkEnum.enum;
export type Framework = z.infer<typeof frameworkEnum>;

export const StarterKit = laravelStarterKitEnum.enum;
export type StarterKit = z.infer<typeof laravelStarterKitEnum>;

const Authentication = authenticationEnum.enum;
type Authentication = z.infer<typeof authenticationEnum>;

export const QueueService = queueServiceEnum.enum;
export type QueueService = z.infer<typeof queueServiceEnum>;

export const QueueBackend = queueBackendEnum.enum;
export type QueueBackend = z.infer<typeof queueBackendEnum>;

const Database = databaseTypeEnum.enum;

const TestingFramework = testingFrameworkEnum.enum;

const JsPackageManager = jsPackageManagerEnum.enum;

const SymfonyProjectType = symfonyProjectTypeEnum.enum;

export const Mode = modeEnum.enum;

// --- Schema ---

const projectCreationSchema = z.object({
  framework: frameworkEnum,
  extra: extensionSchema,
  generator: z.enum(["fadogen", "cli"]),
  cliDatabase: z.enum(["default", "sqlite", "mysql", "mariadb", "pgsql", "sqlsrv"]),
  cliStarter: z.enum(["none", "react", "vue", "svelte", "livewire", "custom"]),
  cliPackage: z.string(),
  cliAuthentication: z.enum(["native", "workos", "none"]),
  cliClassComponents: z.boolean(),
  cliTeams: z.boolean(),
  cliTesting: z.enum(["default", "pest", "phpunit"]),
  cliNode: z.enum(["default", "npm", "no-node"]),
  cliBoost: z.enum(["default", "boost", "no-boost"]),
  cliForce: z.boolean(),
  directory: z.string().min(1, "required"),
  projectName: z.string().min(1, "required"),
  phpVersion: z.string(),
  // The project's own mode (ADR 0025): it decides nothing for the other
  // projects, and the form opens on the last one chosen here.
  mode: modeEnum,
  database: databaseTypeEnum,
  // Laravel
  starterKit: laravelStarterKitEnum,
  customStarterKitRepo: z.string(),
  authentication: authenticationEnum,
  volt: z.boolean(),
  testingFramework: testingFrameworkEnum,
  jsPackageManager: jsPackageManagerEnum,
  // Laravel features
  queueService: queueServiceEnum,
  queueBackend: queueBackendEnum,
  taskScheduler: z.boolean(),
  reverb: z.boolean(),
  octane: z.boolean(),
  scout: z.boolean(),
  s3Storage: z.boolean(),
  // Symfony
  symfonyProjectType: symfonyProjectTypeEnum,
});

export function isCompiledLaravel(framework: Framework): framework is "rust" | "go" {
  return framework === Framework.rust || framework === Framework.go;
}

export function usesPhpCli(values: Pick<ProjectCreationFormValues, "framework" | "generator">) {
  return values.framework === Framework.laravel && values.generator === "cli";
}

export function toLaravelCliRequest(
  values: ProjectCreationFormValues,
  choices?: OutdatedDatastoreChoices,
): Request_Deserialize {
  const extensions = laravelExtensions(values, choices);
  const optional = extensions ? { extensions } : {};
  const { directory, projectName, framework } = values;
  if (isCompiledLaravel(framework))
    return { directory, projectName, language: framework, ...optional };
  if (!usesPhpCli(values)) throw new Error("Expected a Laravel CLI project");
  const starter = values.cliStarter;
  const official = starter !== "none" && starter !== "custom";
  return {
    directory,
    projectName,
    language: "php" as const,
    ...optional,
    php: {
      version: values.phpVersion,
      database: values.cliDatabase,
      starter,
      package: starter === "custom" ? values.cliPackage.trim() : "",
      authentication: official ? values.cliAuthentication : "native",
      classComponents: starter === "livewire" && values.cliClassComponents,
      teams: official && values.cliTeams,
      testing: values.cliTesting,
      node: values.cliNode,
      boost: values.cliBoost,
      force: values.cliForce,
    },
  };
}

export const projectCreationRefinedSchema = projectCreationSchema.check(
  z.refine(
    (data) =>
      !usesPhpCli(data) || data.cliStarter !== "custom" || data.cliPackage.trim().length > 0,
    {
      message: "customRepoRequired",
      path: ["cliPackage"],
    },
  ),
  z.refine((data) => isCompiledLaravel(data.framework) || data.phpVersion.length > 0, {
    message: "required",
    path: ["phpVersion"],
  }),
  z.refine(
    (data) =>
      !(
        data.framework === Framework.laravel &&
        data.generator === "fadogen" &&
        data.starterKit === StarterKit.custom &&
        data.customStarterKitRepo.trim() === ""
      ),
    {
      message: "customRepoRequired",
      path: ["customStarterKitRepo"],
    },
  ),
);

// --- Types ---

export type ProjectCreationFormValues = z.infer<typeof projectCreationSchema>;

// --- Defaults ---

const defaultProjectCreationValues: ProjectCreationFormValues = {
  framework: Framework.laravel,
  extra: extensionDefaults,
  generator: "fadogen",
  cliDatabase: "default",
  cliStarter: "none",
  cliPackage: "",
  cliAuthentication: "native",
  cliClassComponents: false,
  cliTeams: false,
  cliTesting: "default",
  cliNode: "default",
  cliBoost: "default",
  cliForce: false,
  directory: "",
  projectName: "",
  phpVersion: "",
  mode: Mode.native,
  database: Database.sqlite,
  starterKit: StarterKit.none,
  customStarterKitRepo: "",
  authentication: Authentication.native,
  volt: false,
  testingFramework: TestingFramework.pest,
  jsPackageManager: JsPackageManager.bun,
  queueService: QueueService.none,
  queueBackend: QueueBackend.valkey,
  taskScheduler: false,
  reverb: false,
  octane: false,
  scout: false,
  s3Storage: false,
  symfonyProjectType: SymfonyProjectType.webapp,
};

// --- Form options (shared between useAppForm and withForm) ---

export const projectFormOpts = formOptions({
  defaultValues: defaultProjectCreationValues,
});

// --- Visibility functions ---

export function showsCustomRepo(starterKit: StarterKit): boolean {
  return starterKit === StarterKit.custom;
}

export function showsAuthentication(starterKit: StarterKit): boolean {
  return starterKit !== StarterKit.none && starterKit !== StarterKit.custom;
}

export function showsVolt(starterKit: StarterKit, authentication: Authentication): boolean {
  return starterKit === StarterKit.livewire && authentication !== Authentication.workos;
}

export function showsQueueBackend(queueService: QueueService): boolean {
  return queueService !== QueueService.none;
}

export function availableQueueBackendValues(queueService: QueueService): QueueBackend[] {
  const values: QueueBackend[] = [QueueBackend.valkey, QueueBackend.redis];
  if (queueService !== QueueService.horizon) {
    values.push(QueueBackend.database);
  }
  return values;
}

export function queueBackendOptions(queueService: QueueService, t: TFunction): OptionCardOption[] {
  const all: Record<QueueBackend, OptionCardOption> = {
    [QueueBackend.valkey]: {
      value: QueueBackend.valkey,
      label: "Valkey",
      docUrl: "https://valkey.io",
    },
    [QueueBackend.redis]: { value: QueueBackend.redis, label: "Redis", docUrl: "https://redis.io" },
    [QueueBackend.database]: { value: QueueBackend.database, label: t("Database") },
  };
  return availableQueueBackendValues(queueService).map((v) => all[v]);
}

// --- Option factories ---

export function frameworkOptions(): OptionCardOption[] {
  return [
    {
      value: Framework.laravel,
      label: "Laravel PHP",
      docUrl: "https://laravel.com/docs",
    },
    {
      value: Framework.symfony,
      label: "Symfony",
      docUrl: "https://symfony.com/doc",
    },
    { value: Framework.rust, label: "Laravel Rust", docUrl: "https://github.com/laravel/rust" },
    { value: Framework.go, label: "Laravel Go", docUrl: "https://github.com/laravel/go" },
  ];
}

export function modeOptions(t: TFunction): OptionCardOption[] {
  return [
    {
      value: Mode.native,
      label: t("Native"),
      description: t("Runs on the PHP-FPM of its version"),
    },
    {
      value: Mode.container,
      label: t("Container"),
      description: `${t("Runs in its own Podman pod")}. ${containerModeNote(t)}`,
    },
  ];
}

export function databaseOptions(): OptionCardOption[] {
  return [
    { value: Database.sqlite, label: "SQLite" },
    { value: Database.mysql, label: "MySQL" },
    { value: Database.mariadb, label: "MariaDB" },
    { value: Database.postgresql, label: "PostgreSQL" },
  ];
}

export function starterKitOptions(t: TFunction): OptionCardOption[] {
  return [
    { value: StarterKit.none, label: t("None"), description: t("Blade templates") },
    {
      value: StarterKit.react,
      label: "React",
      docUrl: "https://laravel.com/docs/starter-kits#react",
    },
    { value: StarterKit.vue, label: "Vue", docUrl: "https://laravel.com/docs/starter-kits#vue" },
    {
      value: StarterKit.livewire,
      label: "Livewire",
      docUrl: "https://laravel.com/docs/starter-kits#livewire",
    },
    {
      value: StarterKit.custom,
      label: t("Custom"),
      description: t("Starter kit from a Git repository"),
    },
  ];
}

export function authenticationOptions(t: TFunction): OptionCardOption[] {
  return [
    { value: Authentication.native, label: t("Native") },
    {
      value: Authentication.workos,
      label: "WorkOS",
      description: t("SSO and directory sync"),
      docUrl: "https://workos.com",
    },
  ];
}

export function testingFrameworkOptions(): OptionCardOption[] {
  return [
    { value: TestingFramework.pest, label: "Pest", docUrl: "https://pestphp.com" },
    { value: TestingFramework.phpunit, label: "PHPUnit", docUrl: "https://phpunit.de" },
  ];
}

export interface JsPackageManagerAvailability {
  vpInstalled: boolean;
}

export function jsPackageManagerOptions(
  t: TFunction,
  availability: JsPackageManagerAvailability,
): OptionCardOption[] {
  const vpReason = !availability.vpInstalled ? t("Vite+ not installed") : undefined;
  const disabled = !availability.vpInstalled;
  return [
    { value: JsPackageManager.npm, label: "NPM", disabled, disabledReason: vpReason },
    { value: JsPackageManager.pnpm, label: "pnpm", disabled, disabledReason: vpReason },
    { value: JsPackageManager.yarn, label: "Yarn", disabled, disabledReason: vpReason },
    { value: JsPackageManager.bun, label: "Bun", disabled, disabledReason: vpReason },
  ];
}

export function queueServiceOptions(t: TFunction): OptionCardOption[] {
  return [
    { value: QueueService.none, label: t("None") },
    {
      value: QueueService.horizon,
      label: "Horizon",
      description: t("Dashboard for Redis queues"),
      docUrl: "https://laravel.com/docs/horizon",
    },
    {
      value: QueueService.native,
      label: t("Native"),
      description: t("Laravel queue worker"),
      docUrl: "https://laravel.com/docs/queues",
    },
  ];
}

export function symfonyProjectTypeOptions(t: TFunction): OptionCardOption[] {
  return [
    {
      value: SymfonyProjectType.webapp,
      label: t("Web Application"),
      description: t("Twig, Doctrine, and forms"),
    },
    { value: SymfonyProjectType.api, label: "API", description: t("Serializer and validation") },
    {
      value: SymfonyProjectType.microservice,
      label: t("Microservice"),
      description: t("Lightweight configuration"),
    },
  ];
}

// --- Feature card definitions ---

type FeatureDef = {
  label: string;
  description: string;
  docUrl?: string;
};

export function laravelFeatureDefs(t: TFunction) {
  return {
    volt: {
      label: "Volt",
      description: t("Single-file Livewire components"),
    },
    taskScheduler: {
      label: t("Task Scheduler"),
      description: t("Scheduled task execution"),
      docUrl: "https://laravel.com/docs/scheduling",
    },
    reverb: {
      label: "Reverb",
      description: t("WebSocket server for broadcasting"),
      docUrl: "https://laravel.com/docs/reverb",
    },
    octane: {
      label: "Octane",
      description: t("Application server using FrankenPHP"),
      docUrl: "https://laravel.com/docs/octane",
    },
    scout: {
      label: "Scout",
      description: t("Full-text search for Eloquent models"),
      docUrl: "https://laravel.com/docs/scout",
    },
    s3Storage: {
      label: t("S3 Storage"),
      description: t("S3-compatible file storage"),
      docUrl: "https://laravel.com/docs/filesystem",
    },
  } satisfies Record<string, FeatureDef>;
}
