-- The loopback ports of a project's native Octane server (ADR 0028): the
-- server's and the admin port of its Caddy, allocated at its first native
-- Octane start and kept for life. Like container_port, uniqueness lives in
-- separate indexes, which NULL values never collide in.
ALTER TABLE projects ADD COLUMN octane_port INTEGER;
ALTER TABLE projects ADD COLUMN octane_admin_port INTEGER;
CREATE UNIQUE INDEX idx_projects_octane_port ON projects(octane_port);
CREATE UNIQUE INDEX idx_projects_octane_admin_port ON projects(octane_admin_port);
