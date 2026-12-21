use super::*;

#[test]
fn select_auth_prefers_agent() {
    let auth = select_auth(Some("ssh-ed25519 AAAA"), Some("KEY"), Some("pw")).unwrap();
    assert!(matches!(auth, SshAuth::Agent { public_key } if public_key == "ssh-ed25519 AAAA"));
}

#[tokio::test]
async fn verify_custom_server_errors_without_credentials() {
    let params = AddCustomServerParams {
        name: "x".to_string(),
        ip: "203.0.113.1".to_string(),
        username: None,
        port: None,
        password: None,
        sudo_password: None,
        agent_public_key: None,
        tunnel: None,
    };
    // No agent key and no password → rejected before any network access.
    assert!(
        matches!(verify_custom_server(&params).await,Err(ServerError::Validation(detail)) if detail.contains("no SSH credentials provided"))
    );
}

#[test]
fn select_auth_uses_private_key_over_password() {
    let auth = select_auth(None, Some("KEY"), Some("pw")).unwrap();
    assert!(matches!(auth, SshAuth::PrivateKey { pem, .. } if pem == "KEY"));
}

#[test]
fn select_auth_falls_back_to_password() {
    let auth = select_auth(None, None, Some("pw")).unwrap();
    assert!(matches!(auth, SshAuth::Password(pw) if pw == "pw"));
}

#[test]
fn select_auth_errors_without_credentials() {
    assert!(matches!(
        select_auth(None, None, None),
        Err(ServerError::Validation(_))
    ));
}

fn sample_tunnel() -> ServerTunnel {
    ServerTunnel {
        integration_id: "int-1".to_string(),
        zone_id: "zone-1".to_string(),
        zone_name: "example.com".to_string(),
        ssh_subdomain: "ssh".to_string(),
        tunnel_id: Some("tid".to_string()),
        tunnel_token: Some("ttok".to_string()),
        dns_record_id: Some("rec".to_string()),
        previous_tunnel_id: None,
        previous_tunnel_token: None,
    }
}

#[test]
fn first_run_steps_without_tunnel_validate_users_then_harden() {
    assert_eq!(
        first_run_steps(false),
        vec![
            FirstRunStep::RunPrepare,
            FirstRunStep::ValidateDeploy,
            FirstRunStep::ValidateAdmin,
            FirstRunStep::Harden,
        ]
    );
}

#[test]
fn first_run_steps_with_tunnel_insert_install_and_verify_before_harden() {
    assert_eq!(
        first_run_steps(true),
        vec![
            FirstRunStep::RunPrepare,
            FirstRunStep::ValidateDeploy,
            FirstRunStep::ValidateAdmin,
            FirstRunStep::InstallTunnelConnector,
            FirstRunStep::VerifyTunnel,
            FirstRunStep::Harden,
        ]
    );
}

#[test]
fn first_run_hardening_is_always_last_so_a_failed_check_never_locks_out() {
    // Safety invariant: hardening disables root/password login and (with a
    // tunnel) closes the public SSH port. The provisioning loop runs these
    // steps in order and short-circuits on the first error, so every check
    // sitting *before* `Harden` is a gate, if it fails, `Harden` is never
    // reached and the server stays reachable for a retry. Asserting the plan
    // ordering therefore asserts the anti-lockout guarantee for both shapes.
    let position = |steps: &[FirstRunStep], target: FirstRunStep| {
        steps
            .iter()
            .position(|s| *s == target)
            .expect("step present")
    };

    for has_tunnel in [false, true] {
        let steps = first_run_steps(has_tunnel);
        let harden = position(&steps, FirstRunStep::Harden);
        assert_eq!(harden, steps.len() - 1, "Harden must be the final step");

        assert!(
            position(&steps, FirstRunStep::ValidateDeploy) < harden,
            "deploy reachability is verified before hardening"
        );
        assert!(
            position(&steps, FirstRunStep::ValidateAdmin) < harden,
            "admin reachability is verified before hardening"
        );

        if has_tunnel {
            let install = position(&steps, FirstRunStep::InstallTunnelConnector);
            let verify = position(&steps, FirstRunStep::VerifyTunnel);
            assert!(
                install < verify,
                "connector is installed before it is verified"
            );
            assert!(
                verify < harden,
                "the tunnel is proven before the public SSH port is closed"
            );
        } else {
            assert!(!steps.contains(&FirstRunStep::InstallTunnelConnector));
            assert!(!steps.contains(&FirstRunStep::VerifyTunnel));
        }
    }
}

#[test]
fn reprovision_runs_the_connector_playbook_last_on_tunneled_servers() {
    assert_eq!(
        reprovision_playbooks(false),
        vec![PREPARE_SSH_PLAYBOOK, PROVISION_PLAYBOOK]
    );
    let with_tunnel = reprovision_playbooks(true);
    assert_eq!(
        with_tunnel,
        vec![
            PREPARE_SSH_PLAYBOOK,
            PROVISION_PLAYBOOK,
            CLOUDFLARE_TUNNEL_PLAYBOOK,
        ]
    );
    // A tunneled re-provisioning rides through the connector it manages: an
    // image-tag update is applied by a detached restart that severs that very
    // session, so the connector playbook must be the last thing the run does,
    // any playbook after it would be killed mid-run. The port-closing
    // PROVISION_PLAYBOOK still runs under the established session (which
    // survives it via ESTABLISHED,RELATED), as on the first run.
    assert_eq!(*with_tunnel.last().unwrap(), CLOUDFLARE_TUNNEL_PLAYBOOK);
}

#[test]
fn cloudflared_image_tag_is_pinned() {
    // The connector image is pinned by tag, never floating (ADR 0005): no
    // `latest`, no AutoUpdate. Updates ship as a deliberate bump of this
    // constant applied at re-provisioning.
    assert!(!CLOUDFLARED_IMAGE_TAG.is_empty());
    assert_ne!(CLOUDFLARED_IMAGE_TAG, "latest");
    assert!(
        CLOUDFLARED_IMAGE_TAG
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.'),
        "tag must be a release version, not a channel name"
    );
}

#[test]
fn provisioning_vars_sets_users_and_keys_with_no_tunnel_by_default() {
    let vars = provisioning_vars("MANAGED_PUB", "ADMIN_PUB", None);
    assert_eq!(vars.get("fadogen_target_user").unwrap(), MANAGED_USER);
    assert_eq!(vars.get("fadogen_admin_user").unwrap(), ADMIN_USER);
    assert_eq!(vars.get("fadogen_ssh_public_key").unwrap(), "MANAGED_PUB");
    assert_eq!(vars.get("fadogen_admin_public_key").unwrap(), "ADMIN_PUB");
    assert_eq!(vars.get("has_cloudflare_tunnel").unwrap(), "false");
    // No tunnel → no connector variables. The Docker-era variables must
    // never come back: no playbook consumes them anymore.
    for absent in [
        "tunnel_id",
        "tunnel_token",
        "ssh_hostname",
        "cloudflared_image_tag",
        "dns_providers",
        "acme_email",
        "is_reprovision",
        "ansible_user",
    ] {
        assert!(!vars.contains_key(absent), "{absent} must be absent");
    }
}

#[test]
fn provisioning_vars_exposes_connector_variables_when_tunnel_present() {
    let tunnel = sample_tunnel();
    let vars = provisioning_vars("MP", "AP", Some(&tunnel));
    assert_eq!(vars.get("has_cloudflare_tunnel").unwrap(), "true");
    assert_eq!(vars.get("tunnel_id").unwrap(), "tid");
    assert_eq!(vars.get("tunnel_token").unwrap(), "ttok");
    assert_eq!(vars.get("ssh_hostname").unwrap(), "ssh.example.com");
    // The app pilots the connector image: the pinned tag is handed to the
    // cloudflared role, which templates it into the Quadlet Unit.
    assert_eq!(
        vars.get("cloudflared_image_tag").unwrap(),
        CLOUDFLARED_IMAGE_TAG
    );
    // The synchronous start path is the default: the deferred-restart flag is
    // a re-provisioning concern, added by `reprovision` alone.
    assert!(!vars.contains_key("cloudflared_deferred_restart"));
}
