-- The first-switch data notice (ADR 0016): each local mode owns its
-- services' data, and the switch only promises the runtime. The UI warns
-- once before the first switch to Container mode; this flag records the
-- developer's acknowledgement.
ALTER TABLE settings ADD COLUMN mode_data_notice_acknowledged INTEGER NOT NULL DEFAULT 0;
