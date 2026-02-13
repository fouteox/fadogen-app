import { useCallback } from "react";
import { useTranslation } from "react-i18next";
import { z } from "zod/v4";
import { formOptions } from "@tanstack/react-form";
import type { TFunction } from "i18next";
import type { ErrorTranslator } from "@/hooks/form";
import type { OptionCardOption } from "@/components/composed/option-card";

// --- Enums ---

const frameworkEnum = z.enum(["laravel", "symfony"]);
const databaseTypeEnum = z.enum(["sqlite", "mysql", "mariadb", "postgresql"]);
const laravelStarterKitEnum = z.enum([
  "none",
  "react",
  "vue",
  "livewire",
  "custom",
]);
const authenticationEnum = z.enum(["native", "workos"]);
const testingFrameworkEnum = z.enum(["pest", "phpunit"]);
const jsPackageManagerEnum = z.enum(["bun", "npm"]);
const queueServiceEnum = z.enum(["none", "horizon", "native"]);
const queueBackendEnum = z.enum(["valkey", "redis", "database"]);
const symfonyProjectTypeEnum = z.enum(["webapp", "api", "microservice"]);

// Enum value accessors (each is both a value and a type)
export const Framework = frameworkEnum.enum;
export type Framework = z.infer<typeof frameworkEnum>;

export const StarterKit = laravelStarterKitEnum.enum;
export type StarterKit = z.infer<typeof laravelStarterKitEnum>;

export const Authentication = authenticationEnum.enum;
export type Authentication = z.infer<typeof authenticationEnum>;

export const QueueService = queueServiceEnum.enum;
export type QueueService = z.infer<typeof queueServiceEnum>;

export const QueueBackend = queueBackendEnum.enum;
export type QueueBackend = z.infer<typeof queueBackendEnum>;

export const Database = databaseTypeEnum.enum;

export const TestingFramework = testingFrameworkEnum.enum;

export const JsPackageManager = jsPackageManagerEnum.enum;

export const SymfonyProjectType = symfonyProjectTypeEnum.enum;

// --- Schema ---

export const projectCreationSchema = z.object({
  framework: frameworkEnum,
  directory: z.string().min(1, "required"),
  projectName: z.string().min(1, "required"),
  phpVersion: z.string().min(1, "required"),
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

export const projectCreationRefinedSchema = projectCreationSchema.check(
  z.refine(
    (data) =>
      !(
        data.framework === Framework.laravel &&
        data.starterKit === StarterKit.custom &&
        data.customStarterKitRepo.trim() === ""
      ),
    {
      message: "customRepoRequired",
      path: ["customStarterKitRepo"],
    }
  )
);

// --- Types ---

export type ProjectCreationFormValues = z.infer<typeof projectCreationSchema>;

// --- Defaults ---

export const defaultProjectCreationValues: ProjectCreationFormValues = {
  framework: Framework.laravel,
  directory: "",
  projectName: "",
  phpVersion: "",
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
  return (
    starterKit !== StarterKit.none && starterKit !== StarterKit.custom
  );
}

export function showsVolt(
  starterKit: StarterKit,
  authentication: Authentication,
): boolean {
  return (
    starterKit === StarterKit.livewire &&
    authentication !== Authentication.workos
  );
}

export function showsQueueBackend(queueService: QueueService): boolean {
  return queueService !== QueueService.none;
}

export function availableQueueBackendValues(
  queueService: QueueService,
): QueueBackend[] {
  const values: QueueBackend[] = [QueueBackend.valkey, QueueBackend.redis];
  if (queueService !== QueueService.horizon) {
    values.push(QueueBackend.database);
  }
  return values;
}

export function queueBackendOptions(
  queueService: QueueService,
  t: TFunction,
): OptionCardOption[] {
  const all: Record<QueueBackend, OptionCardOption> = {
    [QueueBackend.valkey]: { value: QueueBackend.valkey, label: "Valkey", docUrl: "https://valkey.io" },
    [QueueBackend.redis]: { value: QueueBackend.redis, label: "Redis", docUrl: "https://redis.io" },
    [QueueBackend.database]: { value: QueueBackend.database, label: t("Database") },
  };
  return availableQueueBackendValues(queueService).map((v) => all[v]);
}

// --- Normalization ---

export function normalizeProjectConfig(
  values: ProjectCreationFormValues
): ProjectCreationFormValues {
  const normalized = { ...values };

  if (normalized.framework === Framework.symfony) {
    normalized.starterKit = StarterKit.none;
    normalized.customStarterKitRepo = "";
    normalized.authentication = Authentication.native;
    normalized.volt = false;
    normalized.testingFramework = TestingFramework.pest;
    normalized.jsPackageManager = JsPackageManager.bun;
    normalized.queueService = QueueService.none;
    normalized.queueBackend = QueueBackend.valkey;
    normalized.taskScheduler = false;
    normalized.reverb = false;
    normalized.octane = false;
    normalized.scout = false;
    normalized.s3Storage = false;
  }

  if (normalized.framework === Framework.laravel) {
    normalized.symfonyProjectType = SymfonyProjectType.webapp;

    if (!showsCustomRepo(normalized.starterKit)) {
      normalized.customStarterKitRepo = "";
    }
    if (!showsAuthentication(normalized.starterKit)) {
      normalized.authentication = Authentication.native;
    }
    if (!showsVolt(normalized.starterKit, normalized.authentication)) {
      normalized.volt = false;
    }
    if (!showsQueueBackend(normalized.queueService)) {
      normalized.queueBackend = QueueBackend.valkey;
    } else if (!availableQueueBackendValues(normalized.queueService).includes(normalized.queueBackend)) {
      normalized.queueBackend = QueueBackend.valkey;
    }
  }

  return normalized;
}

// --- Error translation ---

function translateFieldErrors(
  errors: Array<{ message?: string } | undefined>,
  t: TFunction,
): Array<{ message?: string } | undefined> {
  return errors.map((err) => {
    if (!err?.message) return err;
    switch (err.message) {
      case "required":
        return { ...err, message: t("This field is required.") };
      case "customRepoRequired":
        return { ...err, message: t("Repository is required for custom starter kit.") };
      case "projectNameTaken":
        return { ...err, message: t("A project with this name already exists in the selected directory.") };
      default:
        return err;
    }
  });
}

export function useProjectErrorTranslator(): ErrorTranslator {
  const { t } = useTranslation();
  return useCallback(
    (errors: Array<{ message?: string } | undefined>) =>
      translateFieldErrors(errors, t),
    [t],
  );
}

// --- Option factories ---

export function frameworkOptions(): OptionCardOption[] {
  return [
    {
      value: Framework.laravel,
      label: "Laravel",
      docUrl: "https://laravel.com/docs",
    },
    {
      value: Framework.symfony,
      label: "Symfony",
      docUrl: "https://symfony.com/doc",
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
    { value: StarterKit.react, label: "React", docUrl: "https://laravel.com/docs/starter-kits#react" },
    { value: StarterKit.vue, label: "Vue", docUrl: "https://laravel.com/docs/starter-kits#vue" },
    { value: StarterKit.livewire, label: "Livewire", docUrl: "https://laravel.com/docs/starter-kits#livewire" },
    { value: StarterKit.custom, label: t("Custom"), description: t("Starter kit from a Git repository") },
  ];
}

export function authenticationOptions(t: TFunction): OptionCardOption[] {
  return [
    { value: Authentication.native, label: t("Native") },
    { value: Authentication.workos, label: "WorkOS", description: t("SSO and directory sync"), docUrl: "https://workos.com" },
  ];
}

export function testingFrameworkOptions(): OptionCardOption[] {
  return [
    { value: TestingFramework.pest, label: "Pest", docUrl: "https://pestphp.com" },
    { value: TestingFramework.phpunit, label: "PHPUnit", docUrl: "https://phpunit.de" },
  ];
}

export function jsPackageManagerOptions(): OptionCardOption[] {
  return [
    { value: JsPackageManager.bun, label: "Bun" },
    { value: JsPackageManager.npm, label: "NPM" },
  ];
}

export function queueServiceOptions(t: TFunction): OptionCardOption[] {
  return [
    { value: QueueService.none, label: t("None") },
    { value: QueueService.horizon, label: "Horizon", description: t("Dashboard for Redis queues"), docUrl: "https://laravel.com/docs/horizon" },
    { value: QueueService.native, label: t("Native"), description: t("Laravel queue worker"), docUrl: "https://laravel.com/docs/queues" },
  ];
}

export function symfonyProjectTypeOptions(t: TFunction): OptionCardOption[] {
  return [
    { value: SymfonyProjectType.webapp, label: t("Web Application"), description: t("Twig, Doctrine, and forms") },
    { value: SymfonyProjectType.api, label: "API", description: t("Serializer and validation") },
    { value: SymfonyProjectType.microservice, label: t("Microservice"), description: t("Lightweight configuration") },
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
