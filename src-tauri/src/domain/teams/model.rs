//! Team domain models.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::envelope::TeamPayload;
use super::error::TeamError;
use crate::domain::integrations::model::IntegrationType;

/// Role of a user within a team.
///
/// Roles gate **write** access only (member management). They are **not** a
/// confidentiality boundary: the outer blob envelope is sealed for *every* member,
/// so any member, `Admin` or `Member`, cryptographically holds *all* team secrets
/// (each server's admin SSH key ≈ root, tunnel tokens, cloud API tokens). A device
/// compromise therefore exposes every credential regardless of role. The
/// privilege-separation primitive is a *separate team*, not a lesser role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum TeamRole {
    /// Full access, including adding/removing members and changing roles.
    Admin,
    /// Can use resources (deploy, view logs) but cannot manage members.
    /// Not a reduced-secret-access role, see the type-level note on blast radius.
    Member,
}

impl FromStr for TeamRole {
    type Err = TeamError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "admin" => Ok(Self::Admin),
            "member" => Ok(Self::Member),
            _ => Err(TeamError::InvalidInput(format!("Invalid role: {}", s))),
        }
    }
}

impl fmt::Display for TeamRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Admin => write!(f, "admin"),
            Self::Member => write!(f, "member"),
        }
    }
}

/// A team that groups integrations, servers and members.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Team {
    /// Unique identifier (UUID).
    pub id: String,
    /// Display name of the team.
    pub name: String,
    /// Optional description.
    pub description: Option<String>,
    /// Gossip topic ID for P2P sync (hex).
    pub topic_id: Option<String>,
    /// Cloud provider integrations.
    pub integrations: Vec<Integration>,
    /// Deployed servers.
    pub servers: Vec<Server>,
    pub deployment_sites: Vec<crate::domain::servers::deployment::shared::DeploymentSite>,
    /// Team members.
    pub members: Vec<TeamMember>,
    /// Number of members in the team.
    pub member_count: u32,
    /// Current user's role in this team.
    pub role: TeamRole,
    /// Whether a member removal left the team's credentials exposed and a
    /// rotation is still required (drives the rotation guide). Cleared when an
    /// admin acknowledges completion.
    pub rotation_required: bool,
    /// The active sites whose secret cannot be published again, and why, which the site
    /// secret notice lists: a member removal or a declared incident waits for a recovery the
    /// app does not offer yet, and concurrent issuances wait for a new secret.
    pub blocked_site_secrets: Vec<crate::domain::servers::deployment::secrets::BlockedSiteSecret>,
    /// When the team was created.
    pub created_at: String,
    /// When the team was last updated.
    pub updated_at: String,
}

/// Database row for a removal tombstone this device publishes.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct TombstoneRow {
    /// SHA-256 hex digest of `blob`.
    pub blob_hash: String,
    pub team_id: String,
    /// Base64 signing identity of the removed member it is served to.
    pub recipient: String,
    pub blob: String,
    pub version: i64,
    /// RFC 3339 instant its retention ends.
    pub expires_at: String,
}

/// Database row for teams table.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct TeamRow {
    pub id: String,
    pub encrypted_blob: Option<String>,
    /// Pinned control-plane TOFU anchor (the immutable genesis-op hash). The mandatory
    /// input to [`decrypt_team_blob`](super::envelope::decrypt_team_blob); a row without
    /// it cannot be authenticated and is skipped fail-closed.
    pub trusted_genesis_hash: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    /// Soft-eviction marker (RFC3339). `None` = active; `Some(ts)` = evicted at `ts`,
    /// the blob and gossip subscription retained for the recovery grace window so an
    /// eclipse-forged eviction stays recoverable. Hidden from the team listing while
    /// set; hard-purged past the grace window.
    pub evicted_at: Option<String>,
}

impl TeamRow {
    /// Convert to Team by combining DB row with decrypted blob payload.
    /// Teams cross the IPC boundary, so secrets are stripped from servers and
    /// integrations, and each credential's [`RotationStatus`] (plus the team-level
    /// `rotation_required`) is **derived** here from the rotation generations,
    /// the single source of truth in the blob.
    pub fn into_team(self, payload: TeamPayload, role: TeamRole) -> Team {
        let blocked_site_secrets =
            crate::domain::servers::deployment::secrets::blocked_site_secrets(&payload);
        let member_count = payload.members.len() as u32;
        let team_gen = payload.rotation_generation;

        let integrations: Vec<Integration> = payload
            .integrations
            .into_iter()
            .map(|i| {
                let rotation = i.derive_rotation(team_gen);
                let mut i = i.strip_sensitive();
                i.rotation = rotation;
                i
            })
            .collect();
        let servers: Vec<Server> = payload
            .servers
            .into_iter()
            .map(|s| {
                let rotation = s.derive_rotation(team_gen);
                let mut s = s.strip_sensitive();
                s.rotation = rotation;
                s
            })
            .collect();

        // A rotation is required while any credential is still exposed.
        let rotation_required = integrations
            .iter()
            .any(|i| i.rotation == Some(RotationStatus::Pending))
            || servers.iter().any(|s| {
                matches!(
                    s.rotation,
                    Some(
                        RotationStatus::Pending
                            | RotationStatus::InProgress
                            | RotationStatus::Failed
                    )
                )
            });

        Team {
            id: self.id,
            name: payload.name,
            description: payload.description,
            topic_id: payload.topic_id,
            integrations,
            servers,
            deployment_sites: payload.deployment_sites,
            members: payload.members,
            member_count,
            role,
            rotation_required,
            blocked_site_secrets,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

/// A member of a team (stored in encrypted blob payload).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TeamMember {
    /// Age public key of the member.
    pub public_key: String,
    /// Display name to identify the member.
    pub name: String,
    /// Role in the team.
    pub role: TeamRole,
    /// When the member was added (RFC3339).
    pub added_at: String,
    /// Base64 Ed25519 **signing-identity** public key, the member's control-plane
    /// authority key, derived from their root identity
    /// ([`derive_signing_identity_seed`](crate::domain::identity::service::derive_signing_identity_seed))
    /// and pinned at invitation. Membership/rotation operations are signed by its
    /// private half (ADR 0006).
    /// `#[serde(default)]` so a member recorded before an identity was pinned hydrates
    /// to an empty string instead of failing to decode.
    #[serde(default)]
    pub signing_identity: String,
}

/// Rotation state of an exposed credential, **derived** at the IPC boundary from
/// per-credential rotation generations (never stored in the blob).
///
/// A removed member already decrypted every secret in the team blob, so the
/// signing-key rotation revokes future *blob* access but not the real provider
/// tokens / SSH keys they still hold. Each member removal bumps the team's
/// [rotation generation](crate::domain::teams::envelope::TeamPayload::rotation_generation);
/// a credential whose `rotated_generation` is behind the team's is **exposed**
/// (`Pending`), one that caught up is `Done`. Server SSH keys, rotated by a
/// background task, additionally surface `InProgress` / `Failed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum RotationStatus {
    /// Exposed and awaiting rotation (`rotated_generation < team generation`).
    Pending,
    /// The automated rotation is currently running (server SSH keys only).
    InProgress,
    /// Rotated up to the team's current generation.
    Done,
    /// The automated rotation failed and can be retried (server SSH keys only).
    Failed,
}

/// A cloud provider integration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Integration {
    /// Unique identifier (UUID).
    pub id: String,
    /// Cloud provider type.
    pub provider: IntegrationType,
    /// JSON-serialized IntegrationCredentials (lives in encrypted blob only).
    pub credentials: String,
    /// When the integration was created (RFC3339).
    pub created_at: String,
    /// The team rotation generation this token was last (re-)issued at. A token
    /// is exposed, held by some removed member, while this is behind the team's
    /// current generation. Set to the current generation when added and when the
    /// token is genuinely re-issued (see `update_integration`).
    #[serde(default)]
    pub rotated_generation: u64,
    /// Rotation status, **derived** at the IPC boundary from
    /// [`Self::rotated_generation`] vs the team generation (see
    /// [`Self::derive_rotation`]). Never stored in the blob.
    #[serde(default)]
    pub rotation: Option<RotationStatus>,
}

impl Integration {
    /// Clears the credentials before returning to the frontend.
    pub fn strip_sensitive(mut self) -> Self {
        self.credentials = String::new();
        self
    }

    /// Whether this token is still exposed at team rotation generation `team_gen`
    /// (a removed member could hold it because it has not been re-issued since).
    pub fn is_exposed(&self, team_gen: u64) -> bool {
        self.rotated_generation < team_gen
    }

    /// Derives the IPC rotation status from the team generation: `None` outside a
    /// rotation window, `Pending` while exposed, `Done` once re-issued.
    pub fn derive_rotation(&self, team_gen: u64) -> Option<RotationStatus> {
        if team_gen == 0 {
            None
        } else if self.is_exposed(team_gen) {
            Some(RotationStatus::Pending)
        } else {
            Some(RotationStatus::Done)
        }
    }

    /// Records a credential update: replaces the stored credentials and, **only if
    /// they actually changed**, advances `rotated_generation` to `team_gen`
    /// (settling an exposed token). Re-saving the SAME credentials must not settle:
    /// validation proves a token works, never that it is NEW, so the token a
    /// removed member holds would otherwise be wrongly marked rotated. Returns
    /// whether it settled.
    pub fn record_reissue(&mut self, new_credentials: String, team_gen: u64) -> bool {
        let reissued = self.credentials != new_credentials;
        self.credentials = new_credentials;
        if reissued {
            self.rotated_generation = team_gen;
        }
        reissued
    }
}

/// A VPS provider integration the team deleted, kept so that the theft of its credential
/// can still be declared once no server carries its provenance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetiredIntegration {
    /// The deleted integration's identifier.
    pub id: String,
    /// Its cloud provider.
    pub provider: IntegrationType,
}

/// Status of a deployed server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ServerStatus {
    Created,
    WaitingForIp,
    Provisioning,
    Ready,
    Failed,
}

/// Cloudflare Tunnel configuration attached to a server.
///
/// The first group of fields is the **desired** config, collected when the
/// server is added (which Cloudflare account/zone owns it, and the SSH
/// subdomain). The `tunnel_*` / `dns_record_id` fields are **materialized** via
/// the Cloudflare API at the start of provisioning (`None` until then). Once
/// materialized, `tunnel_token` is sensitive (BLOB ONLY; stripped before
/// reaching the frontend).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServerTunnel {
    /// Cloudflare integration that owns the zone (and its account).
    pub integration_id: String,
    /// DNS zone id the SSH hostname lives in.
    pub zone_id: String,
    /// DNS zone name, e.g. `example.com`.
    pub zone_name: String,
    /// Subdomain for SSH access, e.g. `ssh` → `ssh.example.com`.
    pub ssh_subdomain: String,
    /// Cloudflare tunnel id (UUID), materialized at provisioning.
    pub tunnel_id: Option<String>,
    /// Tunnel connector token (BLOB ONLY), materialized at provisioning.
    pub tunnel_token: Option<String>,
    /// DNS CNAME record id, materialized at provisioning (for teardown).
    pub dns_record_id: Option<String>,
    /// The tunnel id being replaced during a credential rotation, the crash
    /// anchor of the tunnel-rotation cutover. `Some` only between persisting the
    /// freshly created replacement tunnel and settling the rotation; it lets a
    /// resuming admin tell it is mid-cutover and finish (or roll back) the swap
    /// deterministically instead of minting a third tunnel. Cleared on settle.
    #[serde(default)]
    pub previous_tunnel_id: Option<String>,
    /// The connector token of [`Self::previous_tunnel_id`] (BLOB ONLY), kept so a
    /// resumed swap can roll the on-target connector back to the old tunnel if the
    /// new one never registers. Cleared on settle.
    #[serde(default)]
    pub previous_tunnel_token: Option<String>,
}

impl ServerTunnel {
    /// The SSH hostname clients connect to, e.g. `ssh.example.com`.
    pub fn ssh_hostname(&self) -> String {
        format!("{}.{}", self.ssh_subdomain, self.zone_name)
    }
}

/// The access the app holds on a host whose provisioning has not completed, which
/// decides the identity a new run or a key rotation connects with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum HostAccess {
    /// No key of the app is on the host: only the initial credentials open it.
    #[default]
    Initial,
    /// A run may have authorized the managed and admin keys. The initial
    /// credentials still open the host, which is not hardened.
    KeysDeployed,
    /// The `admin` identity was proven to open the host, through the tunnel when
    /// there is one. Hardening may have closed the initial access since.
    Admin,
}

/// The port a host's sshd listens on unless told otherwise.
pub const DEFAULT_SSH_PORT: u16 = 22;

fn default_ssh_port() -> u16 {
    DEFAULT_SSH_PORT
}

/// A deployed server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Server {
    /// Unique identifier (UUID).
    pub id: String,
    /// Server name.
    pub name: String,
    /// Cloud provider. `None` for custom SSH servers.
    pub provider: Option<IntegrationType>,
    /// Server IP address.
    pub ip: String,
    /// Current status.
    pub status: ServerStatus,
    /// ID at the cloud provider (e.g. droplet ID).
    pub provider_server_id: Option<String>,
    /// ID of the integration used to provision this server (None for manual servers).
    pub integration_id: Option<String>,
    /// Integration whose credential created this server. Detaching the server or
    /// deleting the integration clears [`Self::integration_id`] but keeps this: the
    /// provider credential may still control the machine.
    pub provisioning_integration_id: Option<String>,
    /// Provider-side SSH key id registered at creation, for teardown on delete
    /// (None for manual servers and for Linode, which inlines raw keys).
    pub provider_ssh_key_id: Option<String>,
    // --- Initial access (the FIRST connection only; bootstrap of provisioning) ---
    /// Username for the initial connection (root for cloud, user-chosen for manual).
    pub username: Option<String>,
    /// SSH port this app connects to. A router in front of the host may forward it
    /// to another one, [`Self::sshd_port`].
    pub port: Option<u16>,
    /// Port sshd listens on, on the host itself: the one hardening keeps, the
    /// firewall opens and the tunnel targets.
    #[serde(default = "default_ssh_port")]
    pub sshd_port: u16,
    /// Password for the initial connection (BLOB ONLY; cleared once provisioned).
    pub password: Option<String>,
    /// Sudo password (BLOB ONLY).
    pub sudo_password: Option<String>,
    /// Private key for the initial connection, the app bootstrap key injected
    /// at the provider (cloud). BLOB ONLY; cleared once provisioned.
    pub initial_private_key: Option<String>,
    /// Public key (OpenSSH) of the local SSH-agent identity to use for the
    /// initial connection of a manual server. Selects which agent key signs;
    /// the private key stays in the agent. Cleared once provisioned.
    pub initial_agent_public_key: Option<String>,
    /// The access held on the host until provisioning completes.
    #[serde(default)]
    pub host_access: HostAccess,
    // --- Managed access (ALL connections after provisioning; app-owned) ---
    /// User the app manages post-provisioning (the created `deploy` user, or the
    /// existing non-root user). `Some` exactly when provisioning has completed.
    pub managed_username: Option<String>,
    /// Dedicated app-generated private key for connections after provisioning,
    /// unique per server (BLOB ONLY).
    pub managed_private_key: Option<String>,
    /// Public half of the managed key, deployed to the target during
    /// provisioning (BLOB ONLY).
    pub managed_public_key: Option<String>,
    // --- Admin access (privileged automation identity; app-owned) ---
    /// Dedicated app-generated private key for the `admin` user, the key-only,
    /// passwordless-sudo management identity created on every server during
    /// provisioning. Used for privileged operations (closing the SSH port after
    /// a tunnel lockdown, future re-provisioning). Generated at creation, never
    /// cleared. BLOB ONLY.
    pub admin_private_key: Option<String>,
    /// Public half of the admin key, deployed to the target during provisioning
    /// (BLOB ONLY).
    pub admin_public_key: Option<String>,
    /// Cloudflare Tunnel configuration, when zero-trust SSH access is requested.
    /// `None` for a server reached directly over SSH.
    pub tunnel: Option<ServerTunnel>,
    /// DNS-01 tokens deposited on this server for the ACME challenge, one per
    /// provider and zone. Empty for freshly provisioned servers. The CRDT keeps
    /// them apart from the server's record, keyed by provider and zone, so
    /// concurrent recordings merge.
    #[serde(default)]
    pub dns_providers: Vec<crate::domain::dns01::provider::Dns01Credential>,
    /// The team rotation generation this server's SSH keys were last rotated at.
    /// The server is exposed (a removed member still holds its keys) while this is
    /// behind the team's current generation. A provisioned server catches up via
    /// the background SSH rotation; an unprovisioned one by regenerating its
    /// in-blob keypairs at removal time.
    #[serde(default)]
    pub rotated_generation: u64,
    /// Whether a device is currently running this server's SSH-key rotation
    /// (surfaced as [`RotationStatus::InProgress`]). A transient UI hint, not a
    /// security gate.
    #[serde(default)]
    pub rotation_in_progress: bool,
    /// Human-readable reason for the last failed rotation, shown in the guide so
    /// an admin knows why a retry is needed. Not sensitive.
    #[serde(default)]
    pub rotation_error: Option<String>,
    /// The public half of the bootstrap (root) key a not-yet-settled rotation must
    /// still purge from the cloud server's `authorized_keys`, the crash/retry
    /// anchor of a bootstrap-key rotation (the analogue of
    /// [`ServerTunnel::previous_tunnel_id`]). `Some` only between persisting the new
    /// bootstrap key and settling the rotation. Since the persist overwrites
    /// `initial_private_key`, the original key would otherwise be unrecoverable on a
    /// retry; anchoring its public half here lets a resumed rotation purge exactly
    /// that key from the host (never the just-deployed one), so an interrupted purge
    /// can never orphan a removed member's root key. Cleared on settle. BLOB ONLY.
    #[serde(default)]
    pub previous_initial_public: Option<String>,
    /// The public half of the `deploy` (managed) key a not-yet-settled SSH-key
    /// rotation must still purge from the host, the same crash/retry anchor as
    /// [`Self::previous_initial_public`], for a provisioned server's managed key
    /// (Phase B). `Some` only between persisting the new keypair and settling.
    /// Cleared on settle. BLOB ONLY.
    #[serde(default)]
    pub previous_managed_public: Option<String>,
    /// The public half of the `admin` key a not-yet-settled SSH-key rotation must
    /// still purge from the host (Phase B). Set, consumed and cleared exactly like
    /// [`Self::previous_managed_public`]. Cleared on settle. BLOB ONLY.
    #[serde(default)]
    pub previous_admin_public: Option<String>,
    /// Rotation status, **derived** at the IPC boundary from
    /// [`Self::rotated_generation`] vs the team generation (see
    /// [`Self::derive_rotation`]). Never stored in the blob.
    #[serde(default)]
    pub rotation: Option<RotationStatus>,
    /// When the server was created (RFC3339).
    pub created_at: String,
}

impl Server {
    /// Whether provisioning has completed (the managed user is recorded). Only a
    /// provisioned server has SSH keys deployed on a real host.
    pub fn is_provisioned(&self) -> bool {
        self.managed_username.is_some()
    }

    /// Whether the `admin` identity opens the host: what a run or a rotation
    /// connects with, the initial access being possibly closed.
    pub fn has_admin_access(&self) -> bool {
        self.is_provisioned() || self.host_access == HostAccess::Admin
    }

    /// Whether the managed and admin keys may be authorized on the host, so that
    /// replacing them in the blob alone would leave the old ones working.
    pub fn has_deployed_keys(&self) -> bool {
        self.is_provisioned() || self.host_access != HostAccess::Initial
    }

    /// Whether this server's SSH keys are still exposed at team generation
    /// `team_gen` (a removed member could hold keys not yet rotated past it).
    pub fn is_exposed(&self, team_gen: u64) -> bool {
        self.rotated_generation < team_gen
    }

    /// Whether the credentials of the integration `integration_id` manage the tunnel
    /// this server is reached through, created or still to be.
    pub fn tunnel_belongs_to(&self, integration_id: &str) -> bool {
        self.tunnel
            .as_ref()
            .is_some_and(|tunnel| tunnel.integration_id == integration_id)
    }

    /// Whether a Cloudflare tunnel has been materialized (its connector token
    /// exists in the blob and on the live tunnel). A removed member who held that
    /// token must have it rotated, whether or not the server is provisioned.
    pub fn has_materialized_tunnel(&self) -> bool {
        self.tunnel.as_ref().is_some_and(|t| t.tunnel_id.is_some())
    }

    /// Whether this server still holds a bootstrap key (`initial_private_key`) a
    /// removed member decrypted and that can still reach the host: an
    /// **unprovisioned cloud** server, whose root key the provider injected and
    /// whose host is not hardened yet (root login on, port 22 open, an
    /// unprovisioned cloud server always still carries `initial_private_key`,
    /// which `mark_provisioned` clears only on success, after hardening disables
    /// root SSH). That key lives on the host, so, unlike the regenerated, not-yet-
    /// deployed managed/admin keypairs, it can only be revoked by a real SSH
    /// rotation of root's `authorized_keys` (the background task), never in-blob;
    /// the server therefore stays exposed for it, mirroring a materialized tunnel.
    /// Manual servers (no `initial_private_key`: agent or password auth) and
    /// provisioned ones never qualify.
    pub fn has_exposed_bootstrap(&self) -> bool {
        !self.is_provisioned() && self.initial_private_key.is_some()
    }

    /// Derives the IPC rotation status: `None` outside a rotation window, `Done`
    /// once caught up, or, while exposed, `InProgress` (a rotation is running),
    /// `Failed` (the last attempt errored), or `Pending`.
    pub fn derive_rotation(&self, team_gen: u64) -> Option<RotationStatus> {
        if team_gen == 0 {
            None
        } else if !self.is_exposed(team_gen) {
            Some(RotationStatus::Done)
        } else if self.rotation_in_progress {
            Some(RotationStatus::InProgress)
        } else if self.rotation_error.is_some() {
            Some(RotationStatus::Failed)
        } else {
            Some(RotationStatus::Pending)
        }
    }

    /// Strips sensitive and internal fields before returning to the frontend.
    /// The tunnel's non-sensitive config (zone, subdomain) is kept so the UI
    /// can show the SSH hostname; only its connector token is cleared.
    pub fn strip_sensitive(mut self) -> Self {
        self.password = None;
        self.sudo_password = None;
        self.initial_private_key = None;
        self.initial_agent_public_key = None;
        self.managed_private_key = None;
        self.managed_public_key = None;
        self.admin_private_key = None;
        self.admin_public_key = None;
        self.previous_initial_public = None;
        self.previous_managed_public = None;
        self.previous_admin_public = None;
        self.provider_ssh_key_id = None;
        if let Some(tunnel) = self.tunnel.as_mut() {
            tunnel.tunnel_token = None;
            tunnel.previous_tunnel_token = None;
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn integration(rotated_generation: u64) -> Integration {
        Integration {
            id: "i".to_string(),
            provider: IntegrationType::DigitalOcean,
            credentials: String::new(),
            created_at: "2025-01-01T00:00:00Z".to_string(),
            rotated_generation,
            rotation: None,
        }
    }

    /// An integration's status is derived from its generation vs the team's: no
    /// window (gen 0) → None; behind → Pending; caught up → Done.
    #[test]
    fn integration_rotation_is_derived_from_generation() {
        assert_eq!(integration(0).derive_rotation(0), None);
        assert_eq!(
            integration(0).derive_rotation(2),
            Some(RotationStatus::Pending),
            "a token last issued at gen 0 is exposed once the team is at gen 2"
        );
        assert_eq!(
            integration(2).derive_rotation(2),
            Some(RotationStatus::Done),
            "a token re-issued at the current gen is settled"
        );
    }

    /// `record_reissue` settles a token (advances its generation) ONLY when the
    /// credentials actually change, re-saving the SAME token a removed member
    /// holds must leave it exposed. [scenario #9]
    #[test]
    fn record_reissue_settles_only_on_a_genuine_credential_change() {
        let mut exposed = integration(0); // rotated at gen 0
        exposed.credentials = "OLD".to_string();

        // Re-saving the SAME credentials at team generation 2 does NOT settle it.
        let settled = exposed.record_reissue("OLD".to_string(), 2);
        assert!(!settled);
        assert!(
            exposed.is_exposed(2),
            "re-saving the same token must leave it exposed"
        );

        // A genuine re-issue settles it to the current generation.
        let settled = exposed.record_reissue("NEW".to_string(), 2);
        assert!(settled);
        assert!(
            !exposed.is_exposed(2),
            "a new token settles to the current gen"
        );
    }

    fn server(rotated_generation: u64, provisioned: bool) -> Server {
        Server {
            id: "s".to_string(),
            name: "s".to_string(),
            provider: None,
            ip: "203.0.113.1".to_string(),
            status: ServerStatus::Ready,
            provider_server_id: None,
            integration_id: None,
            provisioning_integration_id: None,
            provider_ssh_key_id: None,
            username: Some("root".to_string()),
            port: Some(22),
            sshd_port: 22,
            password: None,
            sudo_password: None,
            initial_private_key: None,
            initial_agent_public_key: None,
            host_access: HostAccess::Initial,
            managed_username: provisioned.then(|| "deploy".to_string()),
            managed_private_key: Some("PRIV".to_string()),
            managed_public_key: Some("PUB".to_string()),
            admin_private_key: Some("ADMIN".to_string()),
            admin_public_key: Some("ADMINPUB".to_string()),
            tunnel: None,
            dns_providers: vec![],
            rotated_generation,
            rotation_in_progress: false,
            rotation_error: None,
            previous_initial_public: None,
            previous_managed_public: None,
            previous_admin_public: None,
            rotation: None,
            created_at: "2025-01-01T00:00:00Z".to_string(),
        }
    }

    fn materialized_tunnel() -> ServerTunnel {
        ServerTunnel {
            integration_id: "int-cf".to_string(),
            zone_id: "zone".to_string(),
            zone_name: "example.com".to_string(),
            ssh_subdomain: "ssh".to_string(),
            tunnel_id: Some("tid".to_string()),
            tunnel_token: Some("secret".to_string()),
            dns_record_id: Some("rec".to_string()),
            previous_tunnel_id: Some("old-id".to_string()),
            previous_tunnel_token: Some("old-secret".to_string()),
        }
    }

    /// The bootstrap (root) key is exposed exactly for an UNPROVISIONED server
    /// that still carries an `initial_private_key`, a cloud server created but not
    /// yet hardened. A manual server (no `initial_private_key`) and a provisioned
    /// one (key cleared at `mark_provisioned`) never qualify.
    #[test]
    fn has_exposed_bootstrap_only_for_unprovisioned_cloud_servers() {
        // Manual server: no bootstrap key, never exposed (agent/password auth).
        let manual = server(0, false);
        assert!(manual.initial_private_key.is_none());
        assert!(
            !manual.has_exposed_bootstrap(),
            "a manual server has no bootstrap key to rotate"
        );

        // Cloud server, created but not provisioned: bootstrap key still live.
        let mut cloud = server(0, false);
        cloud.initial_private_key = Some("BOOTSTRAP".to_string());
        assert!(
            cloud.has_exposed_bootstrap(),
            "an unprovisioned cloud server still holds its root bootstrap key"
        );

        // Provisioned cloud server: the bootstrap key was cleared at provisioning.
        let mut provisioned = server(0, true);
        provisioned.initial_private_key = None;
        assert!(
            !provisioned.has_exposed_bootstrap(),
            "a provisioned server's bootstrap key is gone (hardened away)"
        );
    }

    /// A tunnel counts as materialized only once its connector token exists, a
    /// removed member who held that token must have it rotated whether or not the
    /// server is provisioned.
    #[test]
    fn has_materialized_tunnel_reflects_a_live_connector_token() {
        let mut s = server(0, false);
        assert!(!s.has_materialized_tunnel(), "no tunnel → not materialized");

        let mut desired = materialized_tunnel();
        desired.tunnel_id = None;
        desired.tunnel_token = None;
        desired.dns_record_id = None;
        s.tunnel = Some(desired);
        assert!(
            !s.has_materialized_tunnel(),
            "a desired-but-unmaterialized tunnel → not materialized"
        );

        s.tunnel = Some(materialized_tunnel());
        assert!(
            s.has_materialized_tunnel(),
            "a materialized tunnel id → materialized"
        );
    }

    /// `strip_sensitive` clears BOTH the current and the previous connector token
    /// (a rotation's crash anchor) before crossing to the frontend, while keeping
    /// the non-sensitive tunnel config so the UI can show the SSH hostname.
    #[test]
    fn strip_sensitive_clears_both_tunnel_tokens_keeps_config() {
        let mut s = server(0, true);
        s.tunnel = Some(materialized_tunnel());

        let t = s.strip_sensitive().tunnel.expect("tunnel kept");
        assert_eq!(t.tunnel_token, None, "connector token cleared");
        assert_eq!(
            t.previous_tunnel_token, None,
            "previous connector token cleared"
        );
        // Non-sensitive config and the (non-secret) ids stay for the UI/teardown.
        assert_eq!(t.zone_name, "example.com");
        assert_eq!(t.ssh_subdomain, "ssh");
        assert_eq!(t.tunnel_id.as_deref(), Some("tid"));
        assert_eq!(t.previous_tunnel_id.as_deref(), Some("old-id"));
    }

    /// A server's status is derived from its generation, plus the in-progress and
    /// error hints while it is still exposed.
    #[test]
    fn server_rotation_is_derived_from_generation_and_hints() {
        assert_eq!(server(0, true).derive_rotation(0), None);
        assert_eq!(
            server(2, true).derive_rotation(2),
            Some(RotationStatus::Done),
            "a server rotated up to the current gen is settled"
        );

        // Exposed (gen 0 < 2): Pending by default, InProgress / Failed via hints.
        assert_eq!(
            server(0, true).derive_rotation(2),
            Some(RotationStatus::Pending)
        );
        let mut running = server(0, true);
        running.rotation_in_progress = true;
        assert_eq!(running.derive_rotation(2), Some(RotationStatus::InProgress));
        let mut failed = server(0, true);
        failed.rotation_error = Some("boom".to_string());
        assert_eq!(failed.derive_rotation(2), Some(RotationStatus::Failed));
    }
}
