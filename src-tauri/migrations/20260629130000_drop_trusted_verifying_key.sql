-- P2.3b authority cutover: the control-plane genesis hash (`trusted_genesis_hash`,
-- pinned once and never advanced) is now the sole TOFU anchor, and the current team
-- data key lives in the control-log fold. The data-plane `trusted_verifying_key`
-- anchor — which advanced on every blob write and was the root of the eclipse (#4) —
-- is no longer read or written, so drop it. (App is pre-production; dev blobs are
-- disposable, no data migration.)
ALTER TABLE teams DROP COLUMN trusted_verifying_key;
