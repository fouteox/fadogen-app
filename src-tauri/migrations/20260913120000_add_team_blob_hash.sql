-- SHA-256 hex digest of `encrypted_blob`, written with every blob. A peer fetching a
-- team blob by digest (ADR 0024) is answered through this index instead of hashing
-- every stored blob, so an unknown digest costs one index lookup.
ALTER TABLE teams ADD COLUMN blob_hash TEXT;
CREATE INDEX idx_teams_blob_hash ON teams (blob_hash);
