use super::*;

#[cfg(unix)]
#[tokio::test]
async fn the_configuration_reaches_its_volume_through_the_php_image() {
    // The Garage image has no shell to write a file with: a throwaway
    // container of the image the gesture just pulled takes the file on
    // its standard input, as root, the volume's directory being root's,
    // and publishes it by a rename, never a half-written file.
    let podman = ScriptedPodman::new().ssh_output(ok());
    let pod = pod(garage(Some("myapp")));
    write_config(&podman, &pod).await.unwrap();

    let calls = podman.calls();
    let [call @ PodmanCall::Ssh { command, .. }] = calls.as_slice() else {
        panic!("one command, got {calls:?}");
    };
    assert_eq!(command, &["sh"]);
    let replayed = replay_podman(&call.script().expect("the write is a script"));
    assert_eq!(
        replayed.args,
        [
            "run",
            "--rm",
            "-i",
            "--user",
            "0:0",
            "--volume",
            "fadogen-myapp-a1b2c3d4-garageconfig-data:/etc/garage",
            "--entrypoint",
            "sh",
            "docker.io/serversideup/php:8.4.28-frankenphp-v5.2.4",
            "-c",
            "cat > \"$1.tmp\" && mv \"$1.tmp\" \"$1\"",
            "sh",
            "/etc/garage/garage.toml",
        ]
    );
    assert_eq!(
        replayed.stdin,
        member_config(&pod).unwrap().as_bytes(),
        "the file travels on stdin byte for byte"
    );
    let config = String::from_utf8(replayed.stdin).unwrap();
    for line in [
        "metadata_dir = \"/var/lib/garage/meta\"",
        "data_dir = \"/var/lib/garage/data\"",
        "rpc_bind_addr = \"127.0.0.1:3901\"",
        "api_bind_addr = \"127.0.0.1:3900\"",
        "api_bind_addr = \"127.0.0.1:3903\"",
    ] {
        assert!(config.contains(line), "{line} missing from:\n{config}");
    }
}

#[test]
fn rpc_identity_follows_the_full_project_id_across_bucket_changes() {
    // Independent SHA-256 vectors for two projects sharing a volume key.
    // An existing node must accept its CLI after a later config rewrite.
    let mut project = pod(garage(None));
    for (id, expected) in [
        (
            "a1b2c3d4-0000",
            "b10b87b4144f193fa04ff1e35c740c247a70bf0d94e033583d26b4d3926c346c",
        ),
        (
            "a1b2c3d4-1111",
            "089f9f12762b7697c46fa13de5884893f270e72ed219a6b3570c0598d977e891",
        ),
    ] {
        project.project_id = id.into();
        for bucket in [None, Some("renamed")] {
            project.garage_member = garage(bucket);
            let config: toml::Table = toml::from_str(&member_config(&project).unwrap()).unwrap();
            assert_eq!(config["rpc_secret"].as_str(), Some(expected));
        }
    }
}

#[tokio::test]
async fn a_bulk_pass_writes_every_switched_on_member_and_names_the_refused() {
    // A Machine recreated since the last gesture lost the volume while
    // the reference copies still name the member: the launch and the
    // dashboard reconciliation write the file too, pod by pod.
    let mut off = pod(garage(None));
    off.slug = "off".into();
    off.enabled = false;
    let mut refused = pod(garage(None));
    refused.slug = "refused".into();
    let pods = [pod(garage(None)), pod(None), off, refused];
    let podman = ScriptedPodman::new().ssh_output(ok()).ssh_output(output(
        125,
        "",
        "no space left on device",
    ));

    let unconfigured = write_configs(&podman, &pods).await;

    assert_eq!(podman.calls().len(), 2, "one write per switched-on member");
    let slugs: Vec<&str> = unconfigured.iter().map(|(slug, _)| slug.as_str()).collect();
    assert_eq!(slugs, ["refused"]);
}

#[tokio::test]
async fn a_refused_configuration_write_fails_the_gesture() {
    let podman = ScriptedPodman::new().ssh_output(output(125, "", "no such image"));
    let failure = write_config(&podman, &pod(garage(None))).await.unwrap_err();
    assert!(failure.to_string().contains("no such image"), "{failure}");
}
