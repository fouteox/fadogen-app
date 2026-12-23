use super::*;
/// A step in the first-run provisioning sequence, ordered so hardening, which
/// disables root/password login and, with a tunnel, closes the public SSH port,
/// only runs after every reachability check has passed. Extracted as data so this
/// safety-critical ordering is unit-testable without any network I/O.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FirstRunStep {
    /// Record that the app's keys may be on the host, before they are.
    RecordDeployedKeys,
    /// Create the `deploy` + `admin` users and deploy their keys.
    RunPrepare,
    /// Confirm the `deploy` user is reachable by its managed key.
    ValidateDeploy,
    /// Confirm the `admin` user is reachable by its key.
    ValidateAdmin,
    /// Install the cloudflared connector (tunnel only).
    InstallTunnelConnector,
    /// Confirm admin access works through the tunnel (tunnel only).
    VerifyTunnel,
    /// Record that `admin` opens the host, so that any later run connects as it.
    RecordAdminAccess,
    /// Harden the host; with a tunnel this also closes the public SSH port.
    Harden,
}

impl FirstRunStep {
    /// The playbook this step runs once its checks and progress are done.
    pub(super) fn playbook(self) -> Option<&'static str> {
        match self {
            // Creates the deploy + admin users and deploys their keys.
            Self::RunPrepare => Some(PREPARE_SSH_PLAYBOOK),
            // Installs the token-based cloudflared connector on the target.
            Self::InstallTunnelConnector => Some(CLOUDFLARE_TUNNEL_PLAYBOOK),
            // With a tunnel, hardening also closes the public SSH port. The
            // established session survives, as ESTABLISHED,RELATED is accepted.
            Self::Harden => Some(PROVISION_PLAYBOOK),
            Self::RecordDeployedKeys
            | Self::ValidateDeploy
            | Self::ValidateAdmin
            | Self::VerifyTunnel
            | Self::RecordAdminAccess => None,
        }
    }
}

/// Builds the ordered first-run step sequence. `Harden` is always last, after
/// both reachability checks and, with a tunnel, after the connector is installed
/// and verified, so a broken key or tunnel aborts the run before access is ever
/// restricted, never locking the server out. Each record comes right before the
/// playbook whose effect it announces, so a run cut at any point leaves the team
/// blob knowing which identity opens the host.
pub(super) fn first_run_steps(has_tunnel: bool) -> Vec<FirstRunStep> {
    let mut steps = vec![
        FirstRunStep::RecordDeployedKeys,
        FirstRunStep::RunPrepare,
        FirstRunStep::ValidateDeploy,
        FirstRunStep::ValidateAdmin,
    ];
    if has_tunnel {
        steps.push(FirstRunStep::InstallTunnelConnector);
        steps.push(FirstRunStep::VerifyTunnel);
    }
    steps.push(FirstRunStep::RecordAdminAccess);
    steps.push(FirstRunStep::Harden);
    steps
}

/// Builds the Ansible extra-vars shared by the provisioning playbooks (managed +
/// admin users/keys, sshd port, tunnel state). Used by both the first-run
/// [`provision`] and [`reprovision`].
pub(super) fn provisioning_vars(
    managed_public: &str,
    admin_public: &str,
    sshd_port: u16,
    tunnel: Option<&ServerTunnel>,
) -> BTreeMap<String, String> {
    let mut vars = BTreeMap::new();
    vars.insert("fadogen_target_user".to_string(), MANAGED_USER.to_string());
    vars.insert(
        "fadogen_ssh_public_key".to_string(),
        managed_public.to_string(),
    );
    vars.insert("fadogen_admin_user".to_string(), ADMIN_USER.to_string());
    vars.insert(
        "fadogen_admin_public_key".to_string(),
        admin_public.to_string(),
    );
    vars.insert("fadogen_sshd_port".to_string(), sshd_port.to_string());
    vars.insert(
        "has_cloudflare_tunnel".to_string(),
        tunnel.is_some().to_string(),
    );
    // Tunnel connector variables (consumed by cloudflare-tunnel.yml; ignored by
    // the other playbooks). Present only when zero-trust SSH is provisioned.
    if let Some(t) = tunnel {
        vars.insert(
            "tunnel_id".to_string(),
            t.tunnel_id.clone().unwrap_or_default(),
        );
        vars.insert(
            "tunnel_token".to_string(),
            t.tunnel_token.clone().unwrap_or_default(),
        );
        vars.insert("ssh_hostname".to_string(), t.ssh_hostname());
        vars.insert(
            "cloudflared_image_tag".to_string(),
            CLOUDFLARED_IMAGE_TAG.to_string(),
        );
    }
    vars
}
/// Ordered playbooks for re-provisioning. On a tunneled server the connector
/// playbook is always **last**: it may schedule a detached connector restart
/// (deferred mode) that severs the tunnel the whole run rides on, so nothing may
/// run after it. `PROVISION_PLAYBOOK`, which re-closes the public SSH port,
/// still executes under the established admin session, which survives it
/// (ESTABLISHED,RELATED), exactly as on the first run. Extracted so the ordering
/// is unit-testable.
pub(super) fn reprovision_playbooks(has_tunnel: bool) -> Vec<&'static str> {
    let mut playbooks = vec![PREPARE_SSH_PLAYBOOK, PROVISION_PLAYBOOK];
    if has_tunnel {
        playbooks.push(CLOUDFLARE_TUNNEL_PLAYBOOK);
    }
    playbooks
}

/// The ordered playbooks of every provisioning flow, first run and
/// re-provisioning, with and without a tunnel, each named for test messages.
#[cfg(test)]
pub(in crate::domain::servers::provisioning) fn provisioning_flows()
-> Vec<(String, Vec<&'static str>)> {
    let mut flows = Vec::new();
    for has_tunnel in [false, true] {
        let tunnel = if has_tunnel { "with" } else { "without" };
        flows.push((
            format!("first run {tunnel} a tunnel"),
            first_run_steps(has_tunnel)
                .into_iter()
                .filter_map(FirstRunStep::playbook)
                .collect(),
        ));
        flows.push((
            format!("re-provisioning {tunnel} a tunnel"),
            reprovision_playbooks(has_tunnel),
        ));
    }
    flows
}
