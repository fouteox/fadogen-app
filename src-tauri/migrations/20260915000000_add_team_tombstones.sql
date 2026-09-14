-- Removal tombstones this device publishes (ADR 0024), each served to the member it
-- removes until its retention ends. They live apart from the team blob, so that a restart
-- still serves them and no count bound pushes one out early, and only a removal by this
-- device adds one.
CREATE TABLE team_tombstones (
    blob_hash TEXT PRIMARY KEY,
    team_id TEXT NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    recipient TEXT NOT NULL,
    blob TEXT NOT NULL,
    version INTEGER NOT NULL,
    expires_at TEXT NOT NULL
);
