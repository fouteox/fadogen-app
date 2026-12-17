//! Reviewable CI artifacts for the bounded deployment channel (ADR 0019/0022).

use super::SiteRequest;
use crate::domain::servers::error::Result;

const SSH_SCRIPT: &str = include_str!("workflow-ssh.sh");

pub fn render(site: &SiteRequest) -> Result<String> {
    site.validate()?;
    let script = SSH_SCRIPT
        .lines()
        .map(|line| format!("          {line}\n"))
        .collect::<String>();
    Ok(include_str!("workflow.yml")
        .replace("__SITE__", &site.id)
        .replace("__REPOSITORY__", &site.repository)
        .replace("__TUNNEL__", if site.tunneled { "true" } else { "false" })
        .replace("          __SSH_SCRIPT__\n", &script))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site() -> SiteRequest {
        SiteRequest {
            id: "demo".into(),
            project_id: "project".into(),
            domain: "app.example.com".into(),
            repository: "ghcr.io/acme/app".into(),
            container_port: 8080,
            blue_port: 18080,
            green_port: 18081,
            health_path: "/ready".into(),
            dns01: None,
            tunneled: false,
        }
    }

    #[test]
    fn workflow_builds_a_sha_tag_and_keeps_the_deploy_key_out_of_the_build_job() {
        let artifact = render(&site()).unwrap();
        let jobs = artifact.split_once("  build:\n").expect("build job").1;
        let (build, deploy) = jobs.split_once("  deploy:\n").expect("separate deploy job");
        assert!(build.contains("tags: ghcr.io/acme/app:${{ github.sha }}"));
        assert!(build.contains("persist-credentials: false"));
        assert!(!build.contains("FADOGEN_DEPLOY_KEY"));
        assert!(deploy.contains("permissions: {}"));
        assert!(deploy.contains("FADOGEN_DEPLOY_KEY: ${{ secrets.FADOGEN_DEPLOY_KEY }}"));
        assert!(!deploy.contains("uses:"));
        assert!(artifact.contains("cancel-in-progress: false"));
        assert!(!artifact.contains("pull_request"));
        assert!(!artifact.contains("ssh-keyscan"));
        assert!(!artifact.contains("environment:"));
        assert!(!artifact.contains("APP_KEY"));
    }

    #[test]
    fn only_a_tunneled_site_reaches_its_server_through_the_tunnel() {
        let exposed = render(&site()).unwrap();
        assert!(exposed.contains("FADOGEN_TUNNEL: \"false\""));
        let tunneled = render(&SiteRequest {
            tunneled: true,
            ..site()
        })
        .unwrap();
        assert!(tunneled.contains("FADOGEN_TUNNEL: \"true\""));
        assert!(tunneled.contains("ProxyCommand=$ssh_dir/cloudflared access ssh --hostname %h"));
        assert!(!tunneled.contains("__TUNNEL__"));
    }

    #[test]
    fn the_ci_cloudflared_is_the_bundled_release_checked_by_digest() {
        let versions: serde_json::Value =
            serde_json::from_str(include_str!("../../../../../bundled-versions.json")).unwrap();
        let version = versions["cloudflared"].as_str().unwrap();
        assert!(SSH_SCRIPT.contains(&format!(
            "https://github.com/cloudflare/cloudflared/releases/download/{version}/cloudflared-linux-amd64"
        )));
        assert!(SSH_SCRIPT.contains("sha256sum --check"));
    }

    #[test]
    fn workflow_rejects_repository_and_site_injection_before_rendering() {
        for value in [
            "ghcr.io/acme/app\nrun: evil",
            "ghcr.io/acme/$(touch /tmp/pwned)",
            "ghcr.io/acme/app:latest",
        ] {
            let mut request = site();
            request.repository = value.into();
            assert!(render(&request).is_err());
        }
        let mut request = site();
        request.id = "../other".into();
        assert!(render(&request).is_err());
    }
    #[test]
    fn workflow_actions_are_immutable_and_template_tokens_are_resolved() {
        let artifact = render(&site()).unwrap();
        assert!(!artifact.contains("__SITE__"));
        assert!(!artifact.contains("__REPOSITORY__"));
        assert!(!artifact.contains("__SSH_SCRIPT__"));
        for line in artifact.lines().filter(|line| line.contains("uses:")) {
            let action = line
                .split("uses:")
                .nth(1)
                .unwrap()
                .split_whitespace()
                .next()
                .unwrap();
            let (repository, revision) = action.split_once('@').unwrap();
            assert!(repository.starts_with("actions/") || repository.starts_with("docker/"));
            assert_eq!(revision.len(), 40);
            assert!(revision.chars().all(|c| c.is_ascii_hexdigit()));
        }
    }

    #[cfg(unix)]
    fn run_ssh_fixture(overrides: &[(&str, &str)]) -> (tempfile::TempDir, std::process::Output) {
        let directory = tempfile::tempdir().unwrap();
        let mock = directory.path().join("ssh");
        crate::shared::test_exec::write_executable(
            &mock,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$FADOGEN_TEST_ARGUMENTS\"\nexit 0\n",
            0o700,
        );
        let mut command = std::process::Command::new("bash");
        command
            .arg("-c")
            .arg(SSH_SCRIPT)
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", directory.path().display()),
            )
            .env("RUNNER_TEMP", directory.path())
            .env("FADOGEN_TEST_ARGUMENTS", directory.path().join("arguments"))
            .env("FADOGEN_HOST", "app.example.com")
            .env("FADOGEN_PORT", "2222")
            .env("FADOGEN_REPOSITORY", "ghcr.io/acme/app")
            .env("GITHUB_SHA", "a".repeat(40))
            .env("FADOGEN_TUNNEL", "false")
            .env("FADOGEN_DEPLOY_KEY", "dummy dedicated key")
            .env(
                "FADOGEN_SSH_KNOWN_HOSTS",
                "[app.example.com]:2222 ssh-ed25519 dummy",
            );
        for (name, value) in overrides {
            command.env(name, value);
        }
        let result = command.output().unwrap();
        (directory, result)
    }

    #[test]
    #[cfg(unix)]
    fn workflow_ssh_invokes_only_the_image_and_removes_temporary_credentials() {
        let (directory, output) = run_ssh_fixture(&[]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let arguments = std::fs::read_to_string(directory.path().join("arguments")).unwrap();
        let lines: Vec<_> = arguments.lines().collect();
        assert_eq!(
            lines.last().unwrap(),
            &format!("ghcr.io/acme/app:{}", "a".repeat(40))
        );
        assert_eq!(lines[lines.len() - 2], "deploy@app.example.com");
        assert!(lines.contains(&"StrictHostKeyChecking=yes"));
        assert!(lines.contains(&"IdentitiesOnly=yes"));
        assert!(lines.windows(2).any(|pair| pair == ["-p", "2222"]));
        let files: Vec<_> = std::fs::read_dir(directory.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(
            files.len(),
            2,
            "only the mock and captured arguments survive"
        );
    }

    #[test]
    #[cfg(unix)]
    fn workflow_ssh_rejects_untrusted_host_port_and_image_without_invoking_ssh() {
        for (name, value) in [
            ("FADOGEN_HOST", "-oProxyCommand=evil"),
            ("FADOGEN_HOST", "$(touch pwned)"),
            ("FADOGEN_PORT", "0"),
            ("FADOGEN_PORT", "65536"),
            ("FADOGEN_PORT", "22 -oStrictHostKeyChecking=no"),
            ("FADOGEN_REPOSITORY", "ghcr.io/acme/app;evil"),
            ("GITHUB_SHA", "latest"),
            ("FADOGEN_DEPLOY_KEY", ""),
            ("FADOGEN_SSH_KNOWN_HOSTS", ""),
        ] {
            let (directory, output) = run_ssh_fixture(&[(name, value)]);
            assert!(!output.status.success(), "accepted {name}={value}");
            assert!(!directory.path().join("arguments").exists());
        }
    }
}
