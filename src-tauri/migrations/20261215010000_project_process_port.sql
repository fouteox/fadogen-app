ALTER TABLE projects ADD COLUMN process_port INTEGER CHECK (process_port BETWEEN 1 AND 65535);
