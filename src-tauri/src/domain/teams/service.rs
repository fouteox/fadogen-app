//! Team business logic service.

use sha2::{Digest, Sha256};

use chrono::Utc;
use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;

use super::model::{Integration, IntegrationRow, Server, ServerRow, Team, TeamMember, TeamRole};
use super::{github, opaque};
use super::repository::TeamRepository;
use crate::domain::blob;
use crate::domain::identity;
use crate::error::{AppError, Result};
use crate::infrastructure::paths;
use sqlx::SqlitePool;

// TODO: Remove demo code - Génère des données factices pour la démo
mod demo {
    use super::*;
    use uuid::Uuid;

    const PROVIDERS: &[&str] = &["cloudflare", "digitalocean", "hetzner", "vultr", "linode", "bunny", "github"];
    const SERVER_NAMES: &[&str] = &["web", "api", "db", "cache", "worker", "staging"];

    fn random_range(min: usize, max: usize) -> usize {
        let mut buf = [0u8; 8];
        getrandom::fill(&mut buf).expect("random");
        let n = u64::from_le_bytes(buf) as usize;
        min + (n % (max - min + 1))
    }

    fn random_pick<'a, T>(items: &'a [T]) -> &'a T {
        &items[random_range(0, items.len() - 1)]
    }

    fn capitalize(s: &str) -> String {
        let mut c = s.chars();
        match c.next() {
            None => String::new(),
            Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        }
    }

    /// Génère 2-4 intégrations aléatoires
    pub fn generate_integrations() -> Vec<Integration> {
        let count = random_range(2, 4);
        let now = Utc::now().to_rfc3339();
        (0..count).map(|i| {
            let provider = *random_pick(PROVIDERS);
            Integration {
                id: Uuid::new_v4().to_string(),
                provider: provider.to_string(),
                name: format!("{} #{}", capitalize(provider), i + 1),
                token: format!("demo_token_{}", &Uuid::new_v4().to_string()[..8]),
                created_at: now.clone(),
            }
        }).collect()
    }

    /// Génère 3-6 serveurs aléatoires liés aux intégrations
    pub fn generate_servers(integrations: &[Integration]) -> Vec<Server> {
        let count = random_range(3, 6);
        let now = Utc::now().to_rfc3339();
        (0..count).map(|i| {
            let integration = random_pick(integrations);
            Server {
                id: Uuid::new_v4().to_string(),
                name: format!("{}-{}", random_pick(SERVER_NAMES), i + 1),
                provider: integration.provider.clone(),
                ip: format!("{}.{}.{}.{}",
                    random_range(1, 254), random_range(0, 255),
                    random_range(0, 255), random_range(1, 254)),
                integration_id: integration.id.clone(),
                created_at: now.clone(),
            }
        }).collect()
    }
}

/// Service for team business logic.
pub struct TeamService {
    repo: TeamRepository,
}

impl TeamService {
    /// Creates a new TeamService with SQLite repository.
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            repo: TeamRepository::new(pool),
        }
    }

    // =========================================================================
    // TEAM CRUD
    // =========================================================================

    /// Creates a new local team with the given name.
    /// Also creates a local blob so members can be added later.
    /// `creator_name` is the name of the user creating the team (admin).
    pub async fn create_team(
        &self,
        name: &str,
        description: Option<&str>,
        creator_name: Option<&str>,
    ) -> Result<Team> {
        let row = self.repo.create(name, description).await?;

        // Get current user's public key
        let public_key = self.get_my_public_key()?;
        let now = Utc::now().to_rfc3339();

        // Create member info
        let member = TeamMember {
            public_key: public_key.clone(),
            name: creator_name.unwrap_or_default().to_string(),
            role: TeamRole::Admin,
            added_at: now,
        };

        // TODO: Remove demo code - Génère des intégrations/serveurs aléatoires
        let integrations = demo::generate_integrations();
        let servers = demo::generate_servers(&integrations);

        // Persister en SQLite
        self.save_synced_integrations(&row.id, &integrations).await?;
        self.save_synced_servers(&row.id, &servers).await?;

        // Create payload for blob (avec données démo)
        let payload = opaque::TeamPayload {
            name: name.to_string(),
            description: description.map(String::from),
            integrations: integrations.clone(),
            servers: servers.clone(),
            members: vec![member.clone()],
        };

        // Create members list for blob creation (no repo_token for local teams)
        let members_for_blob = vec![(public_key, TeamRole::Admin, None)];

        // Create and save the blob locally
        let blob_content = opaque::create_team_blob(&members_for_blob, &payload)?;
        let blob_path = paths::team_blob_path(&row.id)?;
        tokio::fs::write(&blob_path, &blob_content).await?;

        Ok(row.into_team(integrations, servers, vec![member], TeamRole::Admin))
    }

    /// Lists all teams with their data.
    /// For synced teams, decrypts the blob to get integrations/servers.
    pub async fn list_teams(&self) -> Result<Vec<Team>> {
        let rows = self.repo.get_all().await?;
        let mut teams = Vec::new();

        // Get secret key once for synced teams
        let secret_key = identity::service::get_private_key()?;

        for row in rows {
            let team = if row.sync_url.is_some() {
                // Synced team: get data from blob
                self.build_synced_team(row, secret_key.as_deref()).await?
            } else {
                // Local team: get data from DB
                self.build_local_team(row).await?
            };
            teams.push(team);
        }

        Ok(teams)
    }

    /// Gets a team by ID.
    pub async fn get_team(&self, id: &str) -> Result<Team> {
        let row = self.repo.get_by_id(id).await?;
        let secret_key = identity::service::get_private_key()?;

        if row.sync_url.is_some() {
            self.build_synced_team(row, secret_key.as_deref()).await
        } else {
            self.build_local_team(row).await
        }
    }

    /// Updates a team's name and description.
    /// Also updates the blob with the new name/description.
    pub async fn update_team(
        &self,
        id: &str,
        name: String,
        description: Option<String>,
    ) -> Result<Team> {
        // Update DB first
        let row = self.repo.update(id, &name, description.as_deref()).await?;

        // Update blob with new name/description
        let blob_path = paths::team_blob_path(id)?;
        if blob_path.exists() {
            let secret_key = identity::service::get_private_key()?
                .ok_or_else(|| AppError::Identity("No age key found".into()))?;
            let blob_content = tokio::fs::read_to_string(&blob_path).await?;

            if let Ok(decrypted) = opaque::decrypt_team_blob(&blob_content, &secret_key) {
                // Only admins can update the blob
                if decrypted.slot_content.is_admin {
                    let mut payload = decrypted.payload;
                    payload.name = name.clone();
                    payload.description = description.clone();

                    self.rebuild_and_push_blob(id, &payload, &decrypted.slot_content, &blob_path)
                        .await?;
                }
            }
        }

        let secret_key = identity::service::get_private_key()?;
        if row.sync_url.is_some() {
            self.build_synced_team(row, secret_key.as_deref()).await
        } else {
            self.build_local_team(row).await
        }
    }

    /// Deletes a team by ID.
    pub async fn delete_team(&self, id: &str) -> Result<()> {
        // Get team to check if synced
        let row = self.repo.get_by_id(id).await?;

        if let Some(sync_url) = &row.sync_url {
            // Remove from user.blob
            self.remove_team_from_user_blob(sync_url)?;

            // Delete cached blob
            let blob_path = paths::team_blob_path(id)?;
            if blob_path.exists() {
                tokio::fs::remove_file(&blob_path).await?;
            }
        }

        // Delete from DB (cascades to integrations/servers)
        self.repo.delete(id).await
    }

    // =========================================================================
    // SYNC OPERATIONS
    // =========================================================================

    /// Derives a deterministic team ID from the repository URL.
    pub fn derive_team_id(repo_url: &str) -> String {
        let mut hasher = Sha256::new();
        hasher.update(repo_url.as_bytes());
        let hash = hasher.finalize();
        // First 16 bytes as hex = 32 characters
        hex::encode(&hash[..16])
    }

    /// Converts a GitHub URL to its raw content URL.
    fn to_raw_github_url(repo_url: &str) -> Result<String> {
        let url = repo_url
            .trim_end_matches('/')
            .strip_prefix("https://github.com/")
            .ok_or_else(|| {
                AppError::Crypto(
                    "Invalid GitHub URL format (expected https://github.com/...)".into(),
                )
            })?;

        Ok(format!(
            "https://raw.githubusercontent.com/{}/main/team.spin",
            url
        ))
    }

    /// Joins a team by fetching and decrypting its blob from GitHub.
    pub async fn join_team(&self, repo_url: &str) -> Result<Team> {
        // 1. Validate URL format
        let _ = Self::to_raw_github_url(repo_url)?;

        // 2. Derive team ID
        let team_id = Self::derive_team_id(repo_url);

        // 3. Check if already joined
        if self.repo.exists_by_sync_url(repo_url).await? {
            return Err(AppError::TeamAlreadyJoined(repo_url.to_string()));
        }

        // 4. Fetch blob from GitHub
        let raw_url = Self::to_raw_github_url(repo_url)?;
        let response = reqwest::get(&raw_url)
            .await
            .map_err(|e| AppError::Crypto(format!("Failed to fetch blob: {}", e)))?;

        if !response.status().is_success() {
            return Err(AppError::Crypto(format!(
                "Failed to fetch blob: HTTP {}",
                response.status()
            )));
        }

        let blob_content = response
            .text()
            .await
            .map_err(|e| AppError::Crypto(format!("Failed to read blob content: {}", e)))?;

        // 5. Get user's private key
        let secret_key = identity::service::get_private_key()?.ok_or_else(|| {
            AppError::Identity("No age key found. Complete onboarding first.".into())
        })?;

        // 6. Trial decrypt
        let decrypted = opaque::decrypt_team_blob(&blob_content, &secret_key)?;

        // 7. Cache blob locally
        let blob_path = paths::team_blob_path(&team_id)?;
        tokio::fs::write(&blob_path, &blob_content).await?;

        // 8. Create team in SQLite
        let row = self
            .repo
            .create_synced(
                &team_id,
                &decrypted.payload.name,
                decrypted.payload.description.as_deref(),
                repo_url,
            )
            .await?;

        // 9. Store integrations and servers
        let integrations = self.save_synced_integrations(&team_id, &decrypted.payload.integrations).await?;
        let servers = self.save_synced_servers(&team_id, &decrypted.payload.servers).await?;

        // 10. Update user.blob with new team URL
        self.add_team_to_user_blob(repo_url)?;

        // 11. Build and return Team
        let role = if decrypted.slot_content.is_admin {
            TeamRole::Admin
        } else {
            TeamRole::Member
        };

        Ok(row.into_team(
            integrations,
            servers,
            decrypted.payload.members,
            role,
        ))
    }

    /// Synchronizes a synced team from GitHub.
    pub async fn sync_team(&self, id: &str) -> Result<Team> {
        // 1. Get team
        let row = self.repo.get_by_id(id).await?;
        let sync_url = row.sync_url.as_ref().ok_or_else(|| {
            AppError::TeamNotFound(format!("{} is not a synced team", id))
        })?;

        // 2. Fetch blob
        let raw_url = Self::to_raw_github_url(sync_url)?;
        let response = reqwest::get(&raw_url)
            .await
            .map_err(|e| AppError::Crypto(format!("Failed to fetch blob: {}", e)))?;

        if !response.status().is_success() {
            self.repo.update_sync_error(id).await?;
            return Err(AppError::Crypto(format!(
                "Failed to fetch blob: HTTP {}",
                response.status()
            )));
        }

        let blob_content = response
            .text()
            .await
            .map_err(|e| AppError::Crypto(format!("Failed to read blob content: {}", e)))?;

        // 3. Get user's private key
        let secret_key = identity::service::get_private_key()?
            .ok_or_else(|| AppError::Identity("No age key found".into()))?;

        // 4. Decrypt
        let decrypted = match opaque::decrypt_team_blob(&blob_content, &secret_key) {
            Ok(d) => d,
            Err(e) => {
                self.repo.update_sync_error(id).await?;
                return Err(e);
            }
        };

        // 5. Update cache
        let blob_path = paths::team_blob_path(id)?;
        tokio::fs::write(&blob_path, &blob_content).await?;

        // 6. Update team data
        self.repo
            .update(id, &decrypted.payload.name, decrypted.payload.description.as_deref())
            .await?;

        // 7. Update integrations and servers
        let integrations = self.save_synced_integrations(id, &decrypted.payload.integrations).await?;
        let servers = self.save_synced_servers(id, &decrypted.payload.servers).await?;

        // 8. Update sync status
        self.repo.update_sync_success(id, None).await?;

        // 9. Get updated row and return
        let updated_row = self.repo.get_by_id(id).await?;
        let role = if decrypted.slot_content.is_admin {
            TeamRole::Admin
        } else {
            TeamRole::Member
        };

        Ok(updated_row.into_team(
            integrations,
            servers,
            decrypted.payload.members,
            role,
        ))
    }

    // =========================================================================
    // MEMBER MANAGEMENT
    // =========================================================================

    /// Adds a member to a team.
    /// Only admins can add members.
    pub async fn add_member(
        &self,
        team_id: &str,
        public_key: &str,
        name: &str,
        role: TeamRole,
    ) -> Result<TeamMember> {
        log::info!("[Teams] add_member called: team_id={}, public_key={}, name={}, role={:?}",
            team_id, public_key, name, role);

        // 1. Get team and decrypt blob
        let (mut payload, slot_content, blob_path) = self.get_team_payload(team_id).await?;
        log::info!("[Teams] Got team payload, current members count: {}", payload.members.len());

        // 2. Verify admin
        if !slot_content.is_admin {
            log::warn!("[Teams] User is not admin, rejecting add_member");
            return Err(AppError::NotAdmin(
                "Only admins can add members".to_string(),
            ));
        }

        // 3. Check if member already exists
        if payload
            .members
            .iter()
            .any(|m| m.public_key == public_key)
        {
            log::warn!("[Teams] Member already exists: {}", public_key);
            return Err(AppError::MemberAlreadyExists(public_key.to_string()));
        }

        // 4. Create new member
        let member = TeamMember {
            public_key: public_key.to_string(),
            name: name.to_string(),
            role,
            added_at: Utc::now().to_rfc3339(),
        };
        payload.members.push(member.clone());
        log::info!("[Teams] Created member, new members count: {}", payload.members.len());

        // 5. Rebuild and push blob
        log::info!("[Teams] Rebuilding blob at {:?}", blob_path);
        self.rebuild_and_push_blob(team_id, &payload, &slot_content, &blob_path)
            .await?;
        log::info!("[Teams] Blob rebuilt successfully");

        Ok(member)
    }

    /// Removes a member from a team.
    /// Only admins can remove members.
    /// Cannot remove yourself.
    pub async fn remove_member(&self, team_id: &str, public_key: &str) -> Result<()> {
        // 1. Get team and decrypt blob
        let (mut payload, slot_content, blob_path) = self.get_team_payload(team_id).await?;

        // 2. Verify admin
        if !slot_content.is_admin {
            return Err(AppError::NotAdmin(
                "Only admins can remove members".to_string(),
            ));
        }

        // 3. Get current user's public key
        let my_pubkey = self.get_my_public_key()?;

        // 4. Cannot remove yourself
        if public_key == my_pubkey {
            return Err(AppError::NotAdmin(
                "Cannot remove yourself from the team".to_string(),
            ));
        }

        // 5. Find and remove member
        let initial_len = payload.members.len();
        payload.members.retain(|m| m.public_key != public_key);

        if payload.members.len() == initial_len {
            return Err(AppError::MemberNotFound(public_key.to_string()));
        }

        // 6. Rebuild and push blob
        self.rebuild_and_push_blob(team_id, &payload, &slot_content, &blob_path)
            .await?;

        Ok(())
    }

    /// Updates a member's role.
    /// Only admins can update roles.
    pub async fn update_member_role(
        &self,
        team_id: &str,
        public_key: &str,
        new_role: TeamRole,
    ) -> Result<TeamMember> {
        // 1. Get team and decrypt blob
        let (mut payload, slot_content, blob_path) = self.get_team_payload(team_id).await?;

        // 2. Verify admin
        if !slot_content.is_admin {
            return Err(AppError::NotAdmin(
                "Only admins can update member roles".to_string(),
            ));
        }

        // 3. Find and update member
        let member = payload
            .members
            .iter_mut()
            .find(|m| m.public_key == public_key)
            .ok_or_else(|| AppError::MemberNotFound(public_key.to_string()))?;

        member.role = new_role;
        let updated_member = member.clone();

        // 4. Rebuild and push blob
        self.rebuild_and_push_blob(team_id, &payload, &slot_content, &blob_path)
            .await?;

        Ok(updated_member)
    }

    /// Updates a member's name, public key, and role.
    /// Only admins can update members.
    pub async fn update_member(
        &self,
        team_id: &str,
        current_public_key: &str,
        new_public_key: &str,
        name: &str,
        role: TeamRole,
    ) -> Result<TeamMember> {
        // 1. Get team and decrypt blob
        let (mut payload, slot_content, blob_path) = self.get_team_payload(team_id).await?;

        // 2. Verify admin
        if !slot_content.is_admin {
            return Err(AppError::NotAdmin(
                "Only admins can update members".to_string(),
            ));
        }

        // 3. If changing public key, check new key doesn't already exist
        if current_public_key != new_public_key
            && payload.members.iter().any(|m| m.public_key == new_public_key)
        {
            return Err(AppError::MemberAlreadyExists(new_public_key.to_string()));
        }

        // 4. Find and update member
        let member = payload
            .members
            .iter_mut()
            .find(|m| m.public_key == current_public_key)
            .ok_or_else(|| AppError::MemberNotFound(current_public_key.to_string()))?;

        member.public_key = new_public_key.to_string();
        member.name = name.to_string();
        member.role = role;
        let updated_member = member.clone();

        // 5. Rebuild and push blob
        self.rebuild_and_push_blob(team_id, &payload, &slot_content, &blob_path)
            .await?;

        Ok(updated_member)
    }

    // =========================================================================
    // IMPORT / EXPORT
    // =========================================================================

    /// Joins a team by importing a .spin file from disk.
    /// Creates a local team (no sync_url).
    pub async fn join_team_from_file(&self, file_path: &str) -> Result<Team> {
        // 1. Read file
        let blob_content = tokio::fs::read_to_string(file_path)
            .await
            .map_err(|e| AppError::Blob(format!("Failed to read file: {}", e)))?;

        // 2. Get user's private key
        let secret_key = identity::service::get_private_key()?
            .ok_or_else(|| AppError::Identity("No age key found".into()))?;

        // 3. Trial decrypt (validates user has access)
        let decrypted = opaque::decrypt_team_blob(&blob_content, &secret_key)?;

        // 4. Create team in DB (generates UUID, no sync_url = local team)
        let row = self
            .repo
            .create(
                &decrypted.payload.name,
                decrypted.payload.description.as_deref(),
            )
            .await?;

        // 5. Cache blob locally with new team ID
        let blob_path = paths::team_blob_path(&row.id)?;
        tokio::fs::write(&blob_path, &blob_content).await?;

        // 6. Save integrations and servers
        let integrations = self
            .save_synced_integrations(&row.id, &decrypted.payload.integrations)
            .await?;
        let servers = self
            .save_synced_servers(&row.id, &decrypted.payload.servers)
            .await?;

        // 7. Return team
        let role = if decrypted.slot_content.is_admin {
            TeamRole::Admin
        } else {
            TeamRole::Member
        };
        Ok(row.into_team(
            integrations,
            servers,
            decrypted.payload.members,
            role,
        ))
    }

    /// Opens a file picker and joins a team from the selected .spin file.
    pub async fn pick_and_join_team_from_file(&self, app: &AppHandle) -> Result<Option<Team>> {
        let file_path = app
            .dialog()
            .file()
            .add_filter("Spin Team", &["spin"])
            .blocking_pick_file();

        if let Some(path) = file_path {
            let path_str = path
                .as_path()
                .ok_or_else(|| AppError::Path("Invalid path".into()))?
                .to_string_lossy()
                .to_string();
            let team = self.join_team_from_file(&path_str).await?;
            return Ok(Some(team));
        }

        Ok(None)
    }

    /// Exports the team blob to a user-chosen .spin file.
    /// Returns the chosen path if successful, None if cancelled.
    pub async fn export_team_blob(
        &self,
        team_id: &str,
        app: &AppHandle,
    ) -> Result<Option<String>> {
        // 1. Verify blob exists
        let blob_path = paths::team_blob_path(team_id)?;
        if !blob_path.exists() {
            return Err(AppError::TeamNotFound(format!(
                "No blob found for team {}",
                team_id
            )));
        }

        // 2. Read blob content
        let blob_content = tokio::fs::read_to_string(&blob_path).await?;

        // 3. Get team name for suggested filename
        let team = self.repo.get_by_id(team_id).await?;
        let suggested_name = format!("{}.spin", sanitize_filename(&team.name));

        // 4. Open save dialog
        let file_path = app
            .dialog()
            .file()
            .add_filter("Spin Team", &["spin"])
            .set_file_name(&suggested_name)
            .blocking_save_file();

        // 5. Write if user selected a path
        if let Some(path) = file_path {
            let dest = path
                .as_path()
                .ok_or_else(|| AppError::Path("Invalid save path".into()))?;
            tokio::fs::write(dest, &blob_content).await?;
            log::info!("[Teams] Exported team blob to {:?}", dest);
            return Ok(Some(dest.display().to_string()));
        }

        Ok(None)
    }

    // =========================================================================
    // PRIVATE HELPERS
    // =========================================================================

    /// Gets the decrypted team payload, slot content, and blob path.
    async fn get_team_payload(
        &self,
        team_id: &str,
    ) -> Result<(opaque::TeamPayload, opaque::SlotContent, std::path::PathBuf)> {
        let blob_path = paths::team_blob_path(team_id)?;

        if !blob_path.exists() {
            return Err(AppError::TeamNotFound(format!(
                "Team {} has no blob (local-only team cannot have members managed)",
                team_id
            )));
        }

        let blob_content = tokio::fs::read_to_string(&blob_path).await?;
        let secret_key = identity::service::get_private_key()?
            .ok_or_else(|| AppError::Identity("No age key found".into()))?;

        let decrypted = opaque::decrypt_team_blob(&blob_content, &secret_key)?;

        Ok((decrypted.payload, decrypted.slot_content, blob_path))
    }

    /// Rebuilds the team blob with updated payload and pushes to GitHub if synced.
    async fn rebuild_and_push_blob(
        &self,
        team_id: &str,
        payload: &opaque::TeamPayload,
        slot_content: &opaque::SlotContent,
        blob_path: &std::path::Path,
    ) -> Result<()> {
        // Build members list for blob creation
        // Admin gets repo_token, others don't
        let members_for_blob: Vec<(String, TeamRole, Option<String>)> = payload
            .members
            .iter()
            .map(|m| {
                let token = if m.role == TeamRole::Admin {
                    slot_content.repo_token.clone()
                } else {
                    None
                };
                (m.public_key.clone(), m.role, token)
            })
            .collect();

        // Create new blob
        let new_blob = opaque::create_team_blob(&members_for_blob, payload)?;

        // Save locally
        tokio::fs::write(blob_path, &new_blob).await?;

        // If team is synced, push to GitHub
        let team_row = self.repo.get_by_id(team_id).await?;
        if let Some(sync_url) = &team_row.sync_url {
            let repo_token = slot_content.repo_token.as_ref().ok_or_else(|| {
                AppError::NotAdmin("Admin without repo_token cannot push changes".to_string())
            })?;

            let (owner, repo) = github::parse_github_url(sync_url)?;
            let sha = github::get_file_sha(&owner, &repo, repo_token).await?;
            github::push_team_blob(
                &owner,
                &repo,
                repo_token,
                &new_blob,
                sha.as_deref(),
                "Update team members",
            )
            .await?;

            // Update sync status
            self.repo.update_sync_success(team_id, None).await?;
        }

        Ok(())
    }

    /// Builds a local team with its integrations and servers from DB.
    /// Also reads the local blob for members list.
    async fn build_local_team(&self, row: super::model::TeamRow) -> Result<Team> {
        let integrations: Vec<Integration> = self
            .repo
            .get_integrations(&row.id)
            .await?
            .into_iter()
            .map(Into::into)
            .collect();

        let servers: Vec<Server> = self
            .repo
            .get_servers(&row.id)
            .await?
            .into_iter()
            .map(Into::into)
            .collect();

        // Try to read members from local blob
        let blob_path = paths::team_blob_path(&row.id)?;
        let (members, role) = if blob_path.exists() {
            let secret_key = identity::service::get_private_key()?
                .ok_or_else(|| AppError::Identity("No age key found".into()))?;
            let blob_content = tokio::fs::read_to_string(&blob_path).await?;
            match opaque::decrypt_team_blob(&blob_content, &secret_key) {
                Ok(decrypted) => {
                    log::info!("[Teams] build_local_team: read {} members from blob", decrypted.payload.members.len());
                    let role = if decrypted.slot_content.is_admin {
                        TeamRole::Admin
                    } else {
                        TeamRole::Member
                    };
                    (decrypted.payload.members, role)
                }
                Err(e) => {
                    log::warn!("[Teams] build_local_team: failed to decrypt blob: {}", e);
                    // Fallback to current user as admin
                    let public_key = self.get_my_public_key()?;
                    (vec![TeamMember {
                        public_key,
                        name: String::new(),
                        role: TeamRole::Admin,
                        added_at: row.created_at.clone(),
                    }], TeamRole::Admin)
                }
            }
        } else {
            log::warn!("[Teams] build_local_team: no blob found at {:?}", blob_path);
            // No blob: return current user as admin (legacy teams)
            let public_key = self.get_my_public_key()?;
            (vec![TeamMember {
                public_key,
                name: String::new(),
                role: TeamRole::Admin,
                added_at: row.created_at.clone(),
            }], TeamRole::Admin)
        };

        Ok(row.into_team(integrations, servers, members, role))
    }

    /// Builds a synced team with data from decrypted blob.
    async fn build_synced_team(
        &self,
        row: super::model::TeamRow,
        secret_key: Option<&str>,
    ) -> Result<Team> {
        // Try to read and decrypt blob
        let blob_path = paths::team_blob_path(&row.id)?;

        if !blob_path.exists() || secret_key.is_none() {
            // No blob or no key: return with DB-cached data
            let integrations: Vec<Integration> = self
                .repo
                .get_integrations(&row.id)
                .await?
                .into_iter()
                .map(Into::into)
                .collect();

            let servers: Vec<Server> = self
                .repo
                .get_servers(&row.id)
                .await?
                .into_iter()
                .map(Into::into)
                .collect();

            // Unknown members when can't decrypt
            return Ok(row.into_team(integrations, servers, vec![], TeamRole::Member));
        }

        let blob_content = tokio::fs::read_to_string(&blob_path).await?;
        let secret_key = secret_key.unwrap();

        match opaque::decrypt_team_blob(&blob_content, secret_key) {
            Ok(decrypted) => {
                let role = if decrypted.slot_content.is_admin {
                    TeamRole::Admin
                } else {
                    TeamRole::Member
                };

                Ok(row.into_team(
                    decrypted.payload.integrations,
                    decrypted.payload.servers,
                    decrypted.payload.members,
                    role,
                ))
            }
            Err(_) => {
                // Can't decrypt: use cached data
                let integrations: Vec<Integration> = self
                    .repo
                    .get_integrations(&row.id)
                    .await?
                    .into_iter()
                    .map(Into::into)
                    .collect();

                let servers: Vec<Server> = self
                    .repo
                    .get_servers(&row.id)
                    .await?
                    .into_iter()
                    .map(Into::into)
                    .collect();

                Ok(row.into_team(integrations, servers, vec![], TeamRole::Member))
            }
        }
    }

    /// Saves integrations from blob to DB and returns them.
    async fn save_synced_integrations(
        &self,
        team_id: &str,
        integrations: &[Integration],
    ) -> Result<Vec<Integration>> {
        let rows: Vec<IntegrationRow> = integrations
            .iter()
            .map(|i| IntegrationRow {
                id: i.id.clone(),
                provider: i.provider.clone(),
                name: i.name.clone(),
                token: i.token.clone(),
                created_at: i.created_at.clone(),
            })
            .collect();

        self.repo.replace_integrations(team_id, &rows).await?;
        Ok(integrations.to_vec())
    }

    /// Saves servers from blob to DB and returns them.
    async fn save_synced_servers(
        &self,
        team_id: &str,
        servers: &[Server],
    ) -> Result<Vec<Server>> {
        let rows: Vec<ServerRow> = servers
            .iter()
            .map(|s| ServerRow {
                id: s.id.clone(),
                name: s.name.clone(),
                provider: s.provider.clone(),
                ip: s.ip.clone(),
                integration_id: if s.integration_id.is_empty() {
                    None
                } else {
                    Some(s.integration_id.clone())
                },
                created_at: s.created_at.clone(),
            })
            .collect();

        self.repo.replace_servers(team_id, &rows).await?;
        Ok(servers.to_vec())
    }

    /// Adds a team repo URL to the user's blob.
    fn add_team_to_user_blob(&self, repo_url: &str) -> Result<()> {
        if !blob::service::has_user_blob()? {
            return Ok(());
        }

        let mut user_blob = blob::service::get_user_blob()?;
        if !user_blob.team_repos.contains(&repo_url.to_string()) {
            user_blob.team_repos.push(repo_url.to_string());
            user_blob.touch();
            blob::service::update_user_blob(&user_blob)?;
        }
        Ok(())
    }

    /// Removes a team repo URL from the user's blob.
    fn remove_team_from_user_blob(&self, repo_url: &str) -> Result<()> {
        if !blob::service::has_user_blob()? {
            return Ok(());
        }

        let mut user_blob = blob::service::get_user_blob()?;
        user_blob.team_repos.retain(|url| url != repo_url);
        user_blob.touch();
        blob::service::update_user_blob(&user_blob)?;
        Ok(())
    }

    /// Gets the current user's public key.
    fn get_my_public_key(&self) -> Result<String> {
        let private_key = identity::service::get_private_key()?
            .ok_or_else(|| AppError::Identity("No age key found".into()))?;
        identity::service::derive_public_key(&private_key)
    }

    // =========================================================================
    // USER BLOB BACKUP (local teams)
    // =========================================================================

    /// Exports all local teams (sync_url=None) for inclusion in the user blob.
    /// Returns a list of LocalTeamBackup containing all team data.
    pub async fn export_local_teams_for_blob(
        &self,
    ) -> Result<Vec<crate::domain::blob::model::LocalTeamBackup>> {
        use crate::domain::blob::model::LocalTeamBackup;

        let rows = self.repo.get_all().await?;
        let secret_key = identity::service::get_private_key()?;
        let mut backups = Vec::new();

        for row in rows {
            // Only export local teams (no sync_url)
            if row.sync_url.is_some() {
                continue;
            }

            log::info!("[Teams] Exporting local team for blob: {} ({})", row.name, row.id);

            // Get integrations and servers from DB
            let integrations: Vec<Integration> = self
                .repo
                .get_integrations(&row.id)
                .await?
                .into_iter()
                .map(Into::into)
                .collect();

            let servers: Vec<Server> = self
                .repo
                .get_servers(&row.id)
                .await?
                .into_iter()
                .map(Into::into)
                .collect();

            // Get members from blob
            let members = self.get_local_team_members(&row.id, secret_key.as_deref()).await;

            let backup = LocalTeamBackup {
                id: row.id,
                name: row.name,
                description: row.description,
                integrations,
                servers,
                members,
                created_at: row.created_at,
                updated_at: row.updated_at,
            };

            backups.push(backup);
        }

        log::info!("[Teams] Exported {} local teams for blob backup", backups.len());
        Ok(backups)
    }

    /// Imports local teams from the user blob backup.
    /// Creates teams in SQLite and their local blobs.
    pub async fn import_local_teams_from_blob(
        &self,
        backups: Vec<crate::domain::blob::model::LocalTeamBackup>,
        creator_name: Option<&str>,
    ) -> Result<()> {
        log::info!("[Teams] Importing {} local teams from blob backup", backups.len());

        for backup in backups {
            // Check if team already exists (by ID)
            if self.repo.exists(&backup.id).await? {
                log::info!("[Teams] Team {} already exists, skipping", backup.id);
                continue;
            }

            log::info!("[Teams] Importing local team: {} ({})", backup.name, backup.id);

            // Create team in DB with the original ID
            let row = self
                .repo
                .create_with_id(
                    &backup.id,
                    &backup.name,
                    backup.description.as_deref(),
                    &backup.created_at,
                    &backup.updated_at,
                )
                .await?;

            // Save integrations
            let integration_rows: Vec<IntegrationRow> = backup
                .integrations
                .iter()
                .map(|i| IntegrationRow {
                    id: i.id.clone(),
                    provider: i.provider.clone(),
                    name: i.name.clone(),
                    token: i.token.clone(),
                    created_at: i.created_at.clone(),
                })
                .collect();
            self.repo.replace_integrations(&row.id, &integration_rows).await?;

            // Save servers
            let server_rows: Vec<ServerRow> = backup
                .servers
                .iter()
                .map(|s| ServerRow {
                    id: s.id.clone(),
                    name: s.name.clone(),
                    provider: s.provider.clone(),
                    ip: s.ip.clone(),
                    integration_id: if s.integration_id.is_empty() {
                        None
                    } else {
                        Some(s.integration_id.clone())
                    },
                    created_at: s.created_at.clone(),
                })
                .collect();
            self.repo.replace_servers(&row.id, &server_rows).await?;

            // Create local blob with members
            let public_key = self.get_my_public_key()?;

            // Use backed up members or create default admin member
            let members = if backup.members.is_empty() {
                vec![TeamMember {
                    public_key: public_key.clone(),
                    name: creator_name.unwrap_or_default().to_string(),
                    role: TeamRole::Admin,
                    added_at: Utc::now().to_rfc3339(),
                }]
            } else {
                backup.members
            };

            let payload = opaque::TeamPayload {
                name: backup.name,
                description: backup.description,
                integrations: backup.integrations,
                servers: backup.servers,
                members: members.clone(),
            };

            // Create members list for blob (all members with their roles)
            let members_for_blob: Vec<(String, TeamRole, Option<String>)> = members
                .iter()
                .map(|m| (m.public_key.clone(), m.role, None))
                .collect();

            let blob_content = opaque::create_team_blob(&members_for_blob, &payload)?;
            let blob_path = paths::team_blob_path(&row.id)?;
            tokio::fs::write(&blob_path, &blob_content).await?;

            log::info!("[Teams] Imported local team: {}", row.id);
        }

        log::info!("[Teams] Local teams import completed");
        Ok(())
    }

    /// Gets members from a local team's blob, with fallback to empty list.
    async fn get_local_team_members(
        &self,
        team_id: &str,
        secret_key: Option<&str>,
    ) -> Vec<TeamMember> {
        let blob_path = match paths::team_blob_path(team_id) {
            Ok(p) => p,
            Err(_) => return Vec::new(),
        };

        if !blob_path.exists() || secret_key.is_none() {
            return Vec::new();
        }

        let blob_content = match tokio::fs::read_to_string(&blob_path).await {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };

        match opaque::decrypt_team_blob(&blob_content, secret_key.unwrap()) {
            Ok(decrypted) => decrypted.payload.members,
            Err(_) => Vec::new(),
        }
    }
}

/// Sanitizes a string for use as a filename.
fn sanitize_filename(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim_matches('_')
        .to_lowercase()
}
