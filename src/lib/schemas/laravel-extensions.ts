import { z } from "zod/v4";
import type { LaravelExtensions_Deserialize, OutdatedDatastoreChoices } from "@/bindings";

export const drivers = {
  logChannel: {
    common: ["default", "stderr", "daily"],
    php: ["stack", "single", "monthly", "slack", "papertrail", "syslog", "errorlog", "null"],
    compiled: ["stdout", "stderr,daily", "laravel-cloud-socket"],
  },
  cacheStore: {
    common: ["default", "database", "redis", "failover"],
    php: ["file", "storage", "array", "octane", "memcached", "dynamodb"],
    compiled: ["memory", "discard"],
  },
  sessionDriver: {
    common: ["default", "database", "redis", "file", "cookie"],
    php: ["array", "memcached", "dynamodb"],
    compiled: ["memory"],
  },
  queueConnection: {
    common: ["default", "database", "redis", "sync", "sqs"],
    php: ["beanstalkd", "background", "deferred", "failover"],
    compiled: ["cloud", "discard"],
  },
  broadcast: { common: ["default", "log", "reverb"], php: ["null"], compiled: ["discard"] },
  search: {
    common: ["default", "database", "typesense", "meilisearch"],
    php: ["algolia", "collection"],
    compiled: ["turbopuffer", "discard"],
  },
  disk: { common: ["default", "local", "public", "garage", "s3"], php: [], compiled: [] },
  mailer: {
    common: ["default", "log", "resend", "ses", "failover"],
    php: ["smtp", "array", "postmark", "roundrobin", "sendmail"],
    compiled: [],
  },
} as const;

export type DriverField = keyof typeof drivers;
export const driverFields = Object.keys(drivers) as DriverField[];

export function choices(field: DriverField, php: boolean, octane: boolean): string[] {
  const options = drivers[field];
  return [...options.common, ...(php ? options.php : options.compiled)].filter(
    (value) => value !== "octane" || octane,
  );
}

export const extensionSchema = z.object({
  enabled: z.boolean(),
  logChannel: z.string(),
  sms: z.enum(["default", "log", "telnyx"]),
  runtime: z.enum(["watch", "direct", "release"]),
  queueSearch: z.boolean(),
  encryptSessions: z.boolean(),
  mode: z.enum(["native", "container"]),
  database: z.enum(["sqlite", "mysql", "mariadb", "postgresql"]),
  cacheStore: z.string(),
  sessionDriver: z.string(),
  queueConnection: z.string(),
  disk: z.string(),
  broadcast: z.string(),
  search: z.string(),
  mailer: z.string(),
  valkey: z.boolean(),
  scheduler: z.boolean(),
  horizon: z.boolean(),
  octane: z.boolean(),
  ssr: z.boolean(),
});

type ExtensionForm = z.infer<typeof extensionSchema>;
export const extensionDefaults: ExtensionForm = {
  enabled: false,
  logChannel: "default",
  sms: "default",
  runtime: "watch",
  queueSearch: false,
  encryptSessions: false,
  mode: "native",
  database: "postgresql",
  cacheStore: "default",
  sessionDriver: "default",
  queueConnection: "default",
  broadcast: "default",
  search: "default",
  disk: "default",
  mailer: "default",
  valkey: false,
  scheduler: false,
  octane: false,
  horizon: false,
  ssr: false,
};

export function needsRedis(
  values: Pick<ExtensionForm, "cacheStore" | "sessionDriver" | "queueConnection">,
) {
  return (
    values.cacheStore === "redis" ||
    values.sessionDriver === "redis" ||
    values.queueConnection === "redis"
  );
}

export function canQueueSearch(search: string, queue: string) {
  return (
    ["typesense", "meilisearch", "algolia", "turbopuffer"].includes(search) &&
    !["sync", "discard"].includes(queue)
  );
}

export function laravelExtensions(
  values: { extra: ExtensionForm; framework: string; phpVersion: string; cliDatabase: string },
  outdatedDatastoreChoices?: OutdatedDatastoreChoices,
): LaravelExtensions_Deserialize | undefined {
  const { extra } = values;
  if (!extra.enabled) return undefined;
  const php = values.framework === "laravel";
  const octane = php && values.phpVersion !== "8.2" && extra.octane;
  const active = (field: DriverField) =>
    choices(field, php, octane).includes(extra[field]) ? extra[field] : "default";
  const connection = {
    cacheStore: active("cacheStore"),
    sessionDriver: active("sessionDriver"),
    queueConnection: active("queueConnection"),
  };
  const logChannel = active("logChannel");
  const search = active("search");
  return {
    ...connection,
    ...(logChannel !== "default" ? { logChannel } : {}),
    ...(extra.encryptSessions ? { encryptSessions: true } : {}),
    ...(extra.queueSearch && canQueueSearch(search, connection.queueConnection)
      ? { queueSearch: true }
      : {}),
    ...(!php && extra.runtime !== "watch" ? { runtime: extra.runtime } : {}),
    ...(!php && extra.sms !== "default" ? { sms: extra.sms } : {}),
    mode: php && values.cliDatabase !== "sqlsrv" ? extra.mode : "native",
    ...(php ? {} : { database: extra.database }),
    broadcast: active("broadcast"),
    search,
    disk: active("disk"),
    mailer: active("mailer"),
    valkey: needsRedis(connection) && extra.valkey,
    horizon: php && connection.queueConnection === "redis" && extra.horizon,
    scheduler: extra.scheduler,
    ssr: !php && extra.ssr,
    octane,
    ...(outdatedDatastoreChoices ? { outdatedDatastoreChoices } : {}),
  };
}
