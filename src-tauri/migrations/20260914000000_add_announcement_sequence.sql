-- Last sequence this device signed into a team blob announcement (ADR 0024). Peers order
-- the announcements of a provider by it, since the version of a blob goes back when a
-- device adopts another branch, and the device records it before signing it, so that it
-- keeps growing across restarts and clock corrections.
ALTER TABLE settings ADD COLUMN announcement_sequence INTEGER NOT NULL DEFAULT 0;
