-- The SHA-256 of the archive each installed PHP minor was extracted from. A
-- rebuild of the same patch publishes another archive, which the version
-- listing then offers as an update. A row installed before this column has
-- none and is offered the published archive once.
ALTER TABLE installed_php_versions ADD COLUMN archive_sha256 TEXT;
