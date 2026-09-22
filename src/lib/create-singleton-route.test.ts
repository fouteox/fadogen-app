import { describe, expect, test } from "bun:test";
import { singletonServiceKeys } from "@/lib/query-keys";
import type { ServiceKey } from "@/lib/create-singleton-route";

// Compile-time guard: `ServiceKey` admits only real singleton services, never
// the `all` key-array nor the `logs` and `credentials` factories, which take
// an argument. Each assignment below type-checks only while its key stays out.
type AssertExcludes<T, Excluded> = Excluded extends T ? never : true;
const _excludesAll: AssertExcludes<ServiceKey, "all"> = true;
const _excludesLogs: AssertExcludes<ServiceKey, "logs"> = true;
const _excludesCredentials: AssertExcludes<ServiceKey, "credentials"> = true;
void _excludesAll;
void _excludesLogs;
void _excludesCredentials;

describe("singleton service keys", () => {
  const serviceIds: ServiceKey[] = ["reverb", "garage", "typesense", "mailpit"];

  test("every service key resolves to a namespaced query key, with no unsafe fallback", () => {
    for (const id of serviceIds) {
      const factory = singletonServiceKeys[id];
      // A real service key is a zero-arg factory (not the `all` array nor the
      // `logs(serviceId)` factory), so no runtime cast/fallback is needed.
      expect(typeof factory).toBe("function");
      const key = factory();
      // The old fallback produced a bare `[serviceId]`; the real key is rooted
      // under the `singleton-services` namespace.
      expect(key[0]).toBe("singleton-services");
      expect(key).toContain(id);
    }
  });
});
