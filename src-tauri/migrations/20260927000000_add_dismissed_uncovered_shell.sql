-- The uncovered login shell (#296) whose startup file the user said they
-- completed by hand. The warning for that shell stays hidden until the
-- login shell changes.
ALTER TABLE settings ADD COLUMN dismissed_uncovered_shell TEXT;
