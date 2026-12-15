CREATE TABLE project_processes (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    command TEXT NOT NULL,
    port INTEGER UNIQUE CHECK (port BETWEEN 1 AND 65535),
    PRIMARY KEY (project_id, name)
);

ALTER TABLE projects ADD COLUMN manual_port INTEGER
    REFERENCES project_processes(port) ON DELETE SET NULL;

CREATE VIEW reserved_project_ports AS
    SELECT container_port AS port FROM projects
    UNION ALL SELECT octane_port FROM projects
    UNION ALL SELECT octane_admin_port FROM projects
    UNION ALL SELECT process_port FROM projects
    UNION ALL SELECT port FROM project_processes;
