-- Initial schema for Fadogen
-- Note: This migration is executed inline in db.rs using CREATE TABLE IF NOT EXISTS

CREATE TABLE IF NOT EXISTS projects (
    id TEXT PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    local_url TEXT NOT NULL UNIQUE,
    php_version TEXT NOT NULL DEFAULT '8.4',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
