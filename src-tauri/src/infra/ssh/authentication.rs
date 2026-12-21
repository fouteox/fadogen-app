use super::{HostKeyVerifier, InfraError, Result, SshAuth, ssh_err};
use russh::client::{self, Handle};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::{PrivateKeyWithHashAlg, decode_secret_key, ssh_key};
use serde::Serialize;
use std::sync::Arc;

/// A freshly generated SSH keypair, in OpenSSH text formats.
pub struct GeneratedKeypair {
    /// OpenSSH-formatted private key (PEM).
    pub private_openssh: String,
    /// `authorized_keys`-formatted public key (`ssh-ed25519 AAAA... `).
    pub public_openssh: String,
}

/// A public-key identity held by the local SSH agent, for selection in the UI.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SshAgentIdentity {
    /// OpenSSH-formatted public key (`ssh-ed25519 AAAA... comment`).
    pub public_key: String,
    /// Comment the agent reports for this identity (often the key's path/email).
    pub comment: String,
    /// SHA-256 fingerprint (`SHA256:...`), shown to disambiguate keys.
    pub fingerprint: String,
}

// The agent stream is kept a concrete type per platform on purpose: a boxed
// `dyn AgentStream` trait object held across an await trips a `Send` inference
// limitation (rustc #102211) once the future reaches the Tauri command layer.

/// Lists the public-key identities currently held by the local SSH agent.
/// Certificates are skipped since only public-key auth is supported here.
#[cfg(unix)]
pub async fn list_agent_identities() -> Result<Vec<SshAgentIdentity>> {
    let mut agent = AgentClient::connect_env().await.map_err(ssh_err)?;
    agent_identities(&mut agent).await
}

#[cfg(windows)]
pub async fn list_agent_identities() -> Result<Vec<SshAgentIdentity>> {
    if let Ok(mut agent) = AgentClient::connect_named_pipe(OPENSSH_AGENT_PIPE).await {
        return agent_identities(&mut agent).await;
    }
    let mut agent = AgentClient::connect_pageant().await.map_err(ssh_err)?;
    agent_identities(&mut agent).await
}

/// Reads and formats the agent's public-key identities.
async fn agent_identities<S>(agent: &mut AgentClient<S>) -> Result<Vec<SshAgentIdentity>>
where
    S: AgentStream + Unpin + Send + 'static,
{
    agent
        .request_identities()
        .await
        .map_err(ssh_err)?
        .into_iter()
        .filter_map(|id| match id {
            AgentIdentity::PublicKey { key, comment } => Some((key, comment)),
            AgentIdentity::Certificate { .. } => None,
        })
        .map(|(key, comment)| {
            Ok(SshAgentIdentity {
                public_key: key.to_openssh().map_err(ssh_err)?,
                comment,
                fingerprint: key.fingerprint(ssh_key::HashAlg::Sha256).to_string(),
            })
        })
        .collect()
}

/// OpenSSH-for-Windows agent named pipe.
#[cfg(windows)]
const OPENSSH_AGENT_PIPE: &str = r"\\.\pipe\openssh-ssh-agent";

/// Generates an Ed25519 keypair. Seeded from the OS CSPRNG via `getrandom`,
/// which avoids depending on a specific `rand_core` version.
pub fn generate_ed25519_keypair() -> Result<GeneratedKeypair> {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(ssh_err)?;

    let private = ssh_key::PrivateKey::from(ssh_key::private::Ed25519Keypair::from_seed(&seed));
    let private_openssh = private
        .to_openssh(ssh_key::LineEnding::LF)
        .map_err(ssh_err)?
        .to_string();
    let public_openssh = private.public_key().to_openssh().map_err(ssh_err)?;

    Ok(GeneratedKeypair {
        private_openssh,
        public_openssh,
    })
}

/// Derives the `authorized_keys`-formatted public key (`ssh-ed25519 AAAA...`)
/// from an OpenSSH/PEM-encoded private key. Used by bootstrap-key rotation to
/// name the old root key to purge from the host's `authorized_keys`.
pub fn public_key_from_private(pem: &str) -> Result<String> {
    let key = decode_secret_key(pem, None).map_err(ssh_err)?;
    key.public_key().to_openssh().map_err(ssh_err)
}

pub(super) async fn authenticate(
    handle: &mut Handle<HostKeyVerifier>,
    username: &str,
    auth: SshAuth,
) -> Result<()> {
    let result = match auth {
        SshAuth::Password(password) => handle
            .authenticate_password(username, password)
            .await
            .map_err(ssh_err)?,
        SshAuth::PrivateKey { pem, passphrase } => {
            let key = decode_secret_key(&pem, passphrase.as_deref()).map_err(ssh_err)?;
            let hash_alg = handle
                .best_supported_rsa_hash()
                .await
                .map_err(ssh_err)?
                .flatten();
            handle
                .authenticate_publickey(
                    username,
                    PrivateKeyWithHashAlg::new(Arc::new(key), hash_alg),
                )
                .await
                .map_err(ssh_err)?
        }
        SshAuth::Agent { public_key } => {
            authenticate_with_agent(handle, username, public_key).await?
        }
    };

    if result.success() {
        Ok(())
    } else {
        Err(InfraError::Ssh("authentication failed".to_string()))
    }
}

/// Authenticates by delegating signing to the local SSH agent for the identity
/// identified by `public_key` (OpenSSH format). Connecting to the agent is
/// platform-specific; the actual auth is shared via [`auth_via_agent`].
#[cfg(unix)]
async fn authenticate_with_agent(
    handle: &mut Handle<HostKeyVerifier>,
    username: &str,
    public_key: String,
) -> Result<client::AuthResult> {
    let mut agent = AgentClient::connect_env().await.map_err(ssh_err)?;
    auth_via_agent(handle, username, public_key, &mut agent).await
}

#[cfg(windows)]
async fn authenticate_with_agent(
    handle: &mut Handle<HostKeyVerifier>,
    username: &str,
    public_key: String,
) -> Result<client::AuthResult> {
    if let Ok(mut agent) = AgentClient::connect_named_pipe(OPENSSH_AGENT_PIPE).await {
        return auth_via_agent(handle, username, public_key, &mut agent).await;
    }
    let mut agent = AgentClient::connect_pageant().await.map_err(ssh_err)?;
    auth_via_agent(handle, username, public_key, &mut agent).await
}

/// Confirms the agent holds `public_key`, then authenticates `handle` by having
/// the agent sign the challenge. Generic over the concrete agent stream so no
/// `dyn` trait object is held across an await (see #102211 note above).
async fn auth_via_agent<S>(
    handle: &mut Handle<HostKeyVerifier>,
    username: &str,
    public_key: String,
    agent: &mut AgentClient<S>,
) -> Result<client::AuthResult>
where
    S: AgentStream + Unpin + Send + 'static,
{
    let key = ssh_key::PublicKey::from_openssh(&public_key).map_err(ssh_err)?;

    // Confirm the agent holds this identity, for a clear error otherwise.
    // Match on fingerprint (key data) since comments may differ.
    let target = key.fingerprint(ssh_key::HashAlg::Sha256);
    let present = agent
        .request_identities()
        .await
        .map_err(ssh_err)?
        .iter()
        .any(|id| id.public_key().fingerprint(ssh_key::HashAlg::Sha256) == target);
    if !present {
        return Err(InfraError::Ssh(
            "selected key is not loaded in the SSH agent (run `ssh-add`)".to_string(),
        ));
    }

    let hash_alg = handle
        .best_supported_rsa_hash()
        .await
        .map_err(ssh_err)?
        .flatten();
    handle
        .authenticate_publickey_with(username, key, hash_alg, agent)
        .await
        .map_err(ssh_err)
}
