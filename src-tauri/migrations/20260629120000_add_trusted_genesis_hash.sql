-- Control-plane TOFU anchor (defect #4): the immutable genesis op hash, pinned
-- once at team creation / join and NEVER advanced (unlike trusted_verifying_key,
-- which advances on every blob write and is what the eclipse attack exploits).
-- Nullable in P2.2 (additive, non-authoritative): populated for teams created or
-- joined from P2.2 onward and enforced on remote frames; the P2.3 authority
-- cutover makes it mandatory and retires the advancing verifying-key anchor.
ALTER TABLE teams ADD COLUMN trusted_genesis_hash TEXT;
