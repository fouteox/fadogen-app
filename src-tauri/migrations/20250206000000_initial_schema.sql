-- Initial database schema (consolidated from pool.rs INIT_SQL + migrations)

CREATE TABLE IF NOT EXISTS watched_directories (
    id TEXT PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS projects (
    id TEXT PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    local_url TEXT NOT NULL UNIQUE,
    php_version TEXT NOT NULL DEFAULT 'default',
    watched_directory_id TEXT REFERENCES watched_directories(id) ON DELETE CASCADE,
    -- The project's local mode (ADR 0025): 'native' renders it to the
    -- PHP-FPM of its version, 'container' to its pod's published port. Both
    -- run side by side on the same machine, so the mode is a property of
    -- the row and never a global setting.
    mode TEXT NOT NULL DEFAULT 'native',
    -- The data notice was acknowledged for THIS project: it announces the
    -- copy its switch performs and the divergence of the two storages
    -- afterwards (ADR 0025), so it belongs to the project that switches.
    mode_notice_acknowledged INTEGER NOT NULL DEFAULT 0,
    -- Born switched on in Container mode: set only for a creation through
    -- Fadogen in that mode (ADR 0017); the intent lives in the row so a
    -- failed birth gesture can never silently lose it.
    container_born_on INTEGER NOT NULL DEFAULT 0,
    -- Octane opt-in (ADR 0014): the Container-mode PHP member runs
    -- octane:start, and the native watcher drives octane:reload (ADR 0018).
    octane INTEGER NOT NULL DEFAULT 0,
    -- Monotonic revision of the birth flag: bumped by every explicit
    -- gesture's write, so an older gesture can tell a NEWER same-valued
    -- gesture from its own write — a boolean alone cannot.
    container_birth_revision INTEGER NOT NULL DEFAULT 0,
    sharing_password TEXT,
    sharing_password_hash TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS settings (
    id                    INTEGER PRIMARY KEY DEFAULT 1 CHECK (id = 1),
    onboarding_completed  INTEGER NOT NULL DEFAULT 0,
    php_default_version   TEXT    NOT NULL DEFAULT '',
    theme                 TEXT    NOT NULL DEFAULT 'system',
    -- The mode the project creation form preselects: the last one chosen
    -- there. It decides nothing by itself — every project carries its own
    -- mode (ADR 0025).
    last_project_mode     TEXT    NOT NULL DEFAULT 'native',
    user_name             TEXT,
    language              TEXT,
    preferred_ide         TEXT,
    minimize_on_startup   INTEGER NOT NULL DEFAULT 0,
    autostart             INTEGER NOT NULL DEFAULT 0,
    pki_completed         INTEGER NOT NULL DEFAULT 0,
    personal_blob_version    INTEGER NOT NULL DEFAULT 0,
    extracted_app_version    TEXT    NOT NULL DEFAULT '',
    current_team_id          TEXT
);

CREATE TABLE IF NOT EXISTS installed_php_versions (
    version TEXT PRIMARY KEY,
    installed_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS installed_composer (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    version TEXT NOT NULL,
    installed_at TEXT NOT NULL
);

INSERT INTO settings DEFAULT VALUES;

CREATE TABLE IF NOT EXISTS user_blob (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    encrypted_data BLOB NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS teams (
    id TEXT PRIMARY KEY,
    trusted_verifying_key TEXT,
    encrypted_blob TEXT,
    previous_encrypted_blob TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS team_peers (
    team_id TEXT NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    node_id TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (team_id, node_id)
);
CREATE INDEX IF NOT EXISTS idx_team_peers_team_id ON team_peers(team_id);

CREATE TABLE IF NOT EXISTS personal_peers (
    node_id TEXT PRIMARY KEY,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS integrations (
    id TEXT PRIMARY KEY,
    team_id TEXT NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    provider TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_integrations_team_id ON integrations(team_id);

CREATE TABLE IF NOT EXISTS servers (
    id TEXT PRIMARY KEY,
    team_id TEXT NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    provider TEXT,
    ip TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'created',
    provider_server_id TEXT,
    integration_id TEXT REFERENCES integrations(id) ON DELETE SET NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_servers_team_id ON servers(team_id);

CREATE TABLE IF NOT EXISTS installed_services (
    id TEXT PRIMARY KEY,
    service_type TEXT NOT NULL,
    major TEXT NOT NULL,
    minor TEXT NOT NULL,
    archive_sha256 TEXT NOT NULL,
    port INTEGER NOT NULL,
    auto_start INTEGER NOT NULL DEFAULT 1,
    installed_at TEXT NOT NULL,
    UNIQUE(service_type, major)
);

CREATE INDEX IF NOT EXISTS idx_services_type ON installed_services(service_type);
CREATE INDEX IF NOT EXISTS idx_services_auto_start ON installed_services(auto_start);

CREATE TABLE IF NOT EXISTS installed_reverb (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    version TEXT NOT NULL,
    archive_sha256 TEXT NOT NULL,
    port INTEGER NOT NULL DEFAULT 8080,
    auto_start INTEGER NOT NULL DEFAULT 1,
    installed_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS installed_garage (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    version TEXT NOT NULL,
    archive_sha256 TEXT NOT NULL,
    s3_port INTEGER NOT NULL DEFAULT 3900,
    auto_start INTEGER NOT NULL DEFAULT 1,
    is_initialized INTEGER NOT NULL DEFAULT 0,
    rpc_secret TEXT NOT NULL,
    installed_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS installed_typesense (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    version TEXT NOT NULL,
    archive_sha256 TEXT NOT NULL,
    port INTEGER NOT NULL DEFAULT 8108,
    auto_start INTEGER NOT NULL DEFAULT 1,
    installed_at TEXT NOT NULL
);
