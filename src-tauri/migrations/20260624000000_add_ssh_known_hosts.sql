-- Per-device record of server SSH host-key fingerprints, captured on first
-- contact and verified on later connections (trust-on-first-use, like
-- known_hosts). Local to this device — never shared via the team blob.
CREATE TABLE ssh_known_hosts (
    server_id TEXT PRIMARY KEY,
    fingerprint TEXT NOT NULL,
    captured_at TEXT NOT NULL
);
