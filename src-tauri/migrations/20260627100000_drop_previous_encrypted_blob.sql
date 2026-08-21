-- The hand-rolled three-way merge needed a base ("previous") blob; team conflict
-- resolution now uses the Loro CRDT, where merge is a snapshot import and causality
-- comes from the version vector. The previous-blob column is therefore dead.
ALTER TABLE teams DROP COLUMN previous_encrypted_blob;
