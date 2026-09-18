import { DEV_MODE, type CopyDue, type DevMode, type UnitRole } from "@/types";

/**
 * The members of a container project still owed its data: an entry into the
 * Container mode failed before their copy, and the token that remembers it
 * still stands (ADR 0025). Database first, the order the page lists the
 * members in.
 *
 * A native project is owed nothing: its next entry copies anyway, and a
 * token left by a gesture refused right after writing it says nothing.
 */
export function membersOwedTheirData(mode: DevMode, copyDue: CopyDue | null): UnitRole[] {
  if (mode !== DEV_MODE.CONTAINER || copyDue === null) return [];
  const owed: UnitRole[] = [];
  if (copyDue.database) owed.push("database");
  if (copyDue.cache) owed.push("cache");
  return owed;
}
