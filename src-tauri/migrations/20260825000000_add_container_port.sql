-- Published container port for each project (ADR 0014): allocated on the
-- project's first switch to container mode, persisted, and reused for life.
-- SQLite's ALTER TABLE cannot add a UNIQUE column directly, so uniqueness is
-- enforced by a separate index; NULL values (no port allocated yet) never
-- collide in a SQLite unique index.
ALTER TABLE projects ADD COLUMN container_port INTEGER;
CREATE UNIQUE INDEX idx_projects_container_port ON projects(container_port);
