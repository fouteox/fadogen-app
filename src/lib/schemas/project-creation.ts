import { useCallback } from "react";
import { useTranslation } from "react-i18next";
import { z } from "zod/v4";
import { formOptions } from "@tanstack/react-form";
import type { TFunction } from "i18next";
import type { ErrorTranslator } from "@/hooks/form";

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

export function availableQueueBackends(
  queueService: QueueService
): { value: QueueBackend; label: string }[] {
  const backends: { value: QueueBackend; label: string }[] = [
    { value: QueueBackend.valkey, label: "Valkey" },
    { value: QueueBackend.redis, label: "Redis" },
  ];
  if (queueService !== QueueService.horizon) {
    backends.push({ value: QueueBackend.database, label: "Database" });
  }
  return backends;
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
    }
    if (
      normalized.queueService === QueueService.horizon &&
      normalized.queueBackend === QueueBackend.database
    ) {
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

// --- Option helpers ---

type OptionDef =
  | { value: string; label: string }
  | { value: string; labelKey: string };

export function resolveOptions(
  options: readonly OptionDef[],
  t: TFunction,
): { value: string; label: string }[] {
  return options.map((opt) => ({
    value: opt.value,
    label: "label" in opt ? opt.label : t(opt.labelKey),
  }));
}

// --- Option constants ---

export const FRAMEWORK_OPTIONS = [
  { value: Framework.laravel, label: "Laravel" },
  { value: Framework.symfony, label: "Symfony" },
];

export const DATABASE_OPTIONS = [
  { value: Database.sqlite, label: "SQLite" },
  { value: Database.mysql, label: "MySQL" },
  { value: Database.mariadb, label: "MariaDB" },
  { value: Database.postgresql, label: "PostgreSQL" },
];

export const STARTER_KIT_OPTIONS_KEY = [
  { value: StarterKit.none, labelKey: "None" },
  { value: StarterKit.react, label: "React" },
  { value: StarterKit.vue, label: "Vue" },
  { value: StarterKit.livewire, label: "Livewire + Volt" },
  { value: StarterKit.custom, labelKey: "Custom" },
] as const;

export const AUTHENTICATION_OPTIONS_KEY = [
  { value: Authentication.native, labelKey: "Native" },
  { value: Authentication.workos, label: "WorkOS" },
] as const;

export const TESTING_FRAMEWORK_OPTIONS = [
  { value: TestingFramework.pest, label: "Pest" },
  { value: TestingFramework.phpunit, label: "PHPUnit" },
];

export const JS_PACKAGE_MANAGER_OPTIONS = [
  { value: JsPackageManager.bun, label: "Bun" },
  { value: JsPackageManager.npm, label: "NPM" },
];

export const QUEUE_SERVICE_OPTIONS_KEY = [
  { value: QueueService.none, labelKey: "None" },
  { value: QueueService.horizon, label: "Horizon" },
  { value: QueueService.native, labelKey: "Native" },
] as const;

export const SYMFONY_PROJECT_TYPE_OPTIONS_KEY = [
  { value: SymfonyProjectType.webapp, labelKey: "Web Application" },
  { value: SymfonyProjectType.api, label: "API" },
  { value: SymfonyProjectType.microservice, labelKey: "Microservice" },
] as const;
