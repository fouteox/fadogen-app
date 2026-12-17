-- A single local restore may be awaiting a keychain update. No secret goes here.
CREATE TABLE recovery_journal (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    committed INTEGER NOT NULL CHECK (committed IN (0, 1))
);
