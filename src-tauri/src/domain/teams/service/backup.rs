use super::*;

impl TeamService {
    /// Exports all teams for inclusion in the user blob.
    /// Preserves the raw encrypted blob (no re-encryption) so P2P sync
    /// continues to work after import on a new device with the same mnemonic.
    pub async fn export_local_teams_for_blob(
        &self,
    ) -> Result<Vec<crate::domain::blob::model::LocalTeamBackup>> {
        use crate::domain::blob::model::{LocalTeamBackup, PeerBackup};

        let rows = self.repo.get_all().await?;
        let peer_repo =
            crate::domain::teams::sync::peers::PeerRepository::new(self.repo.pool().clone());
        let mut backups = Vec::new();

        for row in rows {
            let Some(encrypted_blob) = row.encrypted_blob else {
                log::warn!("[Teams] Skipping team {} for backup: no blob", row.id);
                continue;
            };
            let Some(trusted_genesis_hash) = row.trusted_genesis_hash else {
                log::warn!(
                    "[Teams] Skipping team {} for backup: no genesis anchor",
                    row.id
                );
                continue;
            };

            let peers = match peer_repo.get_peers(&row.id).await {
                Ok(p) => p
                    .into_iter()
                    .map(|p| PeerBackup { node_id: p.node_id })
                    .collect(),
                Err(e) => {
                    log::warn!("[Teams] Failed to load peers for team {}: {}", row.id, e);
                    vec![]
                }
            };

            backups.push(LocalTeamBackup {
                id: row.id,
                encrypted_blob,
                trusted_genesis_hash,
                peers,
                created_at: row.created_at,
                updated_at: row.updated_at,
            });
        }

        Ok(backups)
    }

    /// Imports teams from the user blob backup.
    /// Stores the raw encrypted blob as-is; team data is read from it on demand.
    pub async fn import_local_teams_from_blob(
        &self,
        backups: Vec<crate::domain::blob::model::LocalTeamBackup>,
    ) -> Result<()> {
        let peer_repo =
            crate::domain::teams::sync::peers::PeerRepository::new(self.repo.pool().clone());

        for backup in backups {
            if self.repo.exists(&backup.id).await? {
                log::info!(
                    "[Teams] Skipping import of team {}: already exists",
                    backup.id
                );
                continue;
            }

            // Store the raw blob as-is (preserves topic_id, signing keys, etc.) and pin
            // the genesis anchor carried in the backup (the user's own trusted data) so
            // remote-frame authentication works after import on a new device.
            self.repo
                .create_with_id(
                    &backup.id,
                    &backup.created_at,
                    &backup.updated_at,
                    Some(&backup.encrypted_blob),
                    Some(&backup.trusted_genesis_hash),
                )
                .await?;

            // Restore peers for P2P bootstrap
            for peer in &backup.peers {
                if let Err(e) = peer_repo.upsert_peer(&backup.id, &peer.node_id).await {
                    log::warn!(
                        "[Teams] Failed to insert peer {} for team {}: {}",
                        peer.node_id,
                        backup.id,
                        e
                    );
                }
            }

            log::info!(
                "[Teams] Imported team {} with {} peer(s)",
                backup.id,
                backup.peers.len()
            );
        }

        Ok(())
    }
}
