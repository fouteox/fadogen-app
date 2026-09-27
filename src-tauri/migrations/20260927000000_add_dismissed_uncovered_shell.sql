-- The uncovered login shell whose startup file the user said they
-- completed by hand, issue #296. The warning for that shell stays hidden
-- until the login shell changes.
ALTER TABLE settings ADD COLUMN dismissed_uncovered_shell TEXT;
