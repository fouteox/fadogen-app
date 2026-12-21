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

            let peers = peer_repo
                .get_peers(&row.id)
                .await?
                .into_iter()
                .map(|p| PeerBackup { node_id: p.node_id })
                .collect();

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

    /// Insert new teams and their peers in the same transaction as the restored identity.
    pub(crate) async fn restore_teams(
        tx: &mut sqlx::SqliteConnection,
        backups: &[crate::domain::blob::model::LocalTeamBackup],
    ) -> Result<()> {
        for backup in backups {
            let inserted = sqlx::query("INSERT INTO teams (id, encrypted_blob, blob_hash, trusted_genesis_hash, created_at, updated_at)
                VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT(id) DO NOTHING")
                .bind(&backup.id)
                .bind(&backup.encrypted_blob)
                .bind(crypto::sha256_hex(backup.encrypted_blob.as_bytes()))
                .bind(&backup.trusted_genesis_hash)
                .bind(&backup.created_at)
                .bind(&backup.updated_at)
                .execute(&mut *tx).await?;
            if inserted.rows_affected() == 0 {
                continue;
            }
            for peer in &backup.peers {
                sqlx::query(
                    "INSERT INTO team_peers (team_id, node_id, updated_at)
                     VALUES (?, ?, ?) ON CONFLICT(team_id, node_id) DO NOTHING",
                )
                .bind(&backup.id)
                .bind(&peer.node_id)
                .bind(crate::infra::now_rfc3339())
                .execute(&mut *tx)
                .await?;
            }
        }
        Ok(())
    }
}
