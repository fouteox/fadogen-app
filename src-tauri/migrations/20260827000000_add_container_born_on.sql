-- A project created through Spin while Container mode was active is born
-- switched on (ADR 0017): the intent lives in the row, so a birth gesture
-- failing before any reference copy lands can never silently degrade the
-- project to the watched-directory OFF birth state.
ALTER TABLE projects ADD COLUMN container_born_on INTEGER NOT NULL DEFAULT 0;
