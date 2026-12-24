//! Reviewable CI artifacts for the bounded deployment channel (ADR 0019/0022).

use super::SiteRequest;
use crate::domain::servers::error::Result;

const SSH_SCRIPT: &str = include_str!("workflow-ssh.sh");

pub(crate) fn expand(template: &str) -> String {
    fn indent(source: &str, spaces: usize) -> String {
        source
            .lines()
            .map(|line| format!("{:spaces$}{line}\n", ""))
            .collect()
    }
    template
        .replace(
            "      - __BUILD_STEPS__:\n",
            &indent(include_str!("build-steps.yml"), 6),
        )
        .replace("          __SSH_SCRIPT__\n", &indent(SSH_SCRIPT, 10))
}

pub fn render(site: &SiteRequest) -> Result<String> {
    site.validate()?;
    Ok(expand(include_str!("workflow.yml"))
        .replace("__SITE__", &site.id)
        .replace("__REPOSITORY__", &site.repository)
        .replace("__TUNNEL__", if site.tunneled { "true" } else { "false" }))
}

/// The workflow of a preview environment: each labeled pull request of the
/// repository itself is built and deployed through the environment's own
/// key, and removed once unlabeled or closed.
pub fn render_preview(site: &SiteRequest) -> Result<String> {
    site.validate_preview()?;
    Ok(expand(include_str!("workflow-preview.yml"))
        .replace("__SITE__", &site.id)
        .replace("__REPOSITORY__", &site.repository)
        .replace("__DOMAIN__", &site.domain))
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

    /// GitHub keeps one pending run per group and cancels the previous one, so a
    /// run that deploys nothing must never wait where a release does.
    #[test]
    fn only_the_default_branch_waits_in_the_release_group() {
        let artifact = render(&site()).unwrap();
        assert!(artifact.contains(
            "group: fadogen-deploy-demo-${{ github.ref == format('refs/heads/{0}', github.event.repository.default_branch) && 'release' || github.run_id }}\n"
        ));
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

    fn preview() -> SiteRequest {
        SiteRequest {
            domain: "preview.example.com".into(),
            blue_port: 19000,
            green_port: 19009,
            ..site()
        }
    }

    #[test]
    fn a_preview_workflow_serves_labeled_pull_requests_of_the_repository_only() {
        let artifact = render_preview(&preview()).unwrap();
        for token in ["__SITE__", "__REPOSITORY__", "__DOMAIN__", "__SSH_SCRIPT__"] {
            assert!(!artifact.contains(token), "{token}");
        }
        let (head, jobs) = artifact.split_once("jobs:\n").unwrap();
        assert!(head.contains("pull_request:\n    types: [labeled, synchronize, reopened]\n"));
        assert!(head.contains("pull_request_target:\n    types: [unlabeled, closed]\n"));
        // A run with nothing to do never replaces the pending run of its pull request.
        assert!(head.contains(
            "  group: >-\n    fadogen-preview-demo-${{ github.event.pull_request.number }}${{\n    (github.event_name == 'pull_request') != (github.event.pull_request.state == 'open' &&\n    contains(github.event.pull_request.labels.*.name, 'fadogen-preview')) &&\n    format('-idle-{0}', github.run_id) || '' }}\n"
        ));
        let (build, rest) = jobs.split_once("  deploy:\n").unwrap();
        let (deploy, remove) = rest.split_once("  remove:\n").unwrap();
        for guarded in [build, remove] {
            assert!(
                guarded
                    .contains("github.event.pull_request.head.repo.full_name == github.repository")
            );
        }
        assert!(
            build.contains("contains(github.event.pull_request.labels.*.name, 'fadogen-preview')")
        );
        assert!(build.contains("github.event.pull_request.state == 'open'"));
        assert!(build.contains("tags: ghcr.io/acme/app:${{ github.sha }}"));
        assert!(!build.contains("FADOGEN_PREVIEW_KEY"));
        assert!(deploy.contains("needs: build"));
        assert!(deploy.contains("FADOGEN_DEPLOY_KEY: ${{ secrets.FADOGEN_PREVIEW_KEY }}"));
        assert!(deploy.contains("FADOGEN_PREVIEW_ACTION: deploy"));
        assert!(deploy.contains("https://pr-$FADOGEN_PREVIEW.preview.example.com"));
        assert!(remove.contains(
            "(github.event.pull_request.state != 'open' ||\n       !contains(github.event.pull_request.labels.*.name, 'fadogen-preview'))"
        ));
        assert!(remove.contains("FADOGEN_PREVIEW_ACTION: remove"));
        // GitHub runs no `pull_request` workflow on a pull request in conflict. The event that
        // does run has the repository's secrets, so its job takes no code from the pull request
        // and the job that builds that code never answers it.
        assert!(build.contains("github.event_name == 'pull_request' &&"));
        assert!(remove.contains("github.event_name == 'pull_request_target' &&"));
        assert!(!remove.contains("uses:"));
        assert!(!artifact.contains("secrets.FADOGEN_DEPLOY_KEY"));
        assert!(!artifact.contains("FADOGEN_TUNNEL: \"true\""));
        assert!(
            render_preview(&SiteRequest {
                blue_port: 19009,
                green_port: 19000,
                ..preview()
            })
            .is_err()
        );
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
    fn workflow_ssh_sends_a_preview_its_number_and_image_or_its_removal() {
        let image = format!("ghcr.io/acme/app:{}", "a".repeat(40));
        for (action, expected) in [
            ("deploy", format!("42 {image}")),
            ("remove", "42 remove".to_owned()),
        ] {
            let (directory, output) = run_ssh_fixture(&[
                ("FADOGEN_PREVIEW", "42"),
                ("FADOGEN_PREVIEW_ACTION", action),
            ]);
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let arguments = std::fs::read_to_string(directory.path().join("arguments")).unwrap();
            assert_eq!(arguments.lines().last().unwrap(), expected);
        }
        for overrides in [
            [
                ("FADOGEN_PREVIEW", "0"),
                ("FADOGEN_PREVIEW_ACTION", "deploy"),
            ],
            [
                ("FADOGEN_PREVIEW", "4 2"),
                ("FADOGEN_PREVIEW_ACTION", "deploy"),
            ],
            [
                ("FADOGEN_PREVIEW", "1234567"),
                ("FADOGEN_PREVIEW_ACTION", "remove"),
            ],
            [
                ("FADOGEN_PREVIEW", "42"),
                ("FADOGEN_PREVIEW_ACTION", "register"),
            ],
            [("FADOGEN_PREVIEW", "42"), ("FADOGEN_PREVIEW_ACTION", "")],
        ] {
            let (directory, output) = run_ssh_fixture(&overrides);
            assert!(!output.status.success(), "accepted {overrides:?}");
            assert!(!directory.path().join("arguments").exists());
        }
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
