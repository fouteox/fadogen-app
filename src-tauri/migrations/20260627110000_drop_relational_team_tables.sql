-- Team servers and integrations are read exclusively from the encrypted blob
-- (the Loro CRDT payload is the single source of truth since the migration).
-- These relational mirror tables had zero SELECT readers — pure write-only
-- duplication — so they are removed. Drop `servers` first: it references
-- `integrations` via a foreign key.
DROP TABLE IF EXISTS servers;
DROP TABLE IF EXISTS integrations;
