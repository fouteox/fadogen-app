import { useServiceOpsStore } from "@/stores/service-operations";
import type { ServiceVersionInfo } from "@/types";

/** A stopped MariaDB 11 whose package has an update. */
export const MARIADB: ServiceVersionInfo = {
  id: "mariadb-11",
  serviceType: "mariadb",
  category: "database",
  displayName: "MariaDB",
  major: "11",
  minor: "11.3.5",
  latestMinor: "11.3.5",
  updateAvailable: true,
  support: { state: "supported" },
  port: 3306,
  autoStart: true,
  status: "stopped",
  installedAt: "",
};

const INITIAL_OPERATIONS = useServiceOpsStore.getState();

/**
 * Puts the service operations store back as the app starts it: the store
 * outlives a test, and a flag or an error left in it would reach the next
 * test's tree.
 */
export function resetServiceOperations() {
  useServiceOpsStore.setState(INITIAL_OPERATIONS, true);
}
