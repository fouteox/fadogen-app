-- Persist the exact installed patch (e.g. "8.4.19") for each PHP minor version.
-- The patch is known at install/update time (metadata.latest), so storing it
-- removes the need to spawn `php -v` on every version listing. Nullable: rows
-- created before this column (or the bundled default, registered without
-- metadata) are backfilled once on first read.
ALTER TABLE installed_php_versions ADD COLUMN installed_patch TEXT;
