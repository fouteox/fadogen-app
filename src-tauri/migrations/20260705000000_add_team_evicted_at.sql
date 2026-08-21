-- Soft-eviction marker. When set, the local team blob is RETAINED and its gossip
-- topic stays subscribed, instead of the row being hard-deleted the instant an
-- eviction frame arrives. This converts an eclipse-forged eviction (a removed admin
-- forging a "you are removed" tombstone) from a PERMANENT partition into a transient
-- one: the survivor's legitimate branch can still reach the victim and recover them
-- (remove-wins strikes the forged removal, whose author is the removed admin).
--
-- NULL = active. A non-NULL RFC3339 timestamp = soft-evicted at that instant; the row
-- is hard-purged once it has been evicted longer than the recovery grace window.
ALTER TABLE teams ADD COLUMN evicted_at TEXT;
