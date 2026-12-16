use super::*;

use super::super::restart::restart_candidates;
/// A native project with Octane on, on PHP `version`, whose FrankenPHP
/// is installed, whose tree holds an Octane stub, and whose `php` is a
/// shell script running `script`.
async fn project_on_a_fake_php(
    repo: &SqliteProjectRepository,
    name: &str,
    version: &str,
    script: &str,
) -> Project {
    use std::os::unix::fs::PermissionsExt;
    let frankenphp =
        crate::domain::services::php::frankenphp::binary_path(version).expect("frankenphp path");
    let directory = frankenphp.parent().expect("frankenphp directory");
    std::fs::create_dir_all(directory.join("extensions")).expect("frankenphp directory");
    std::fs::write(&frankenphp, b"").expect("frankenphp");
    std::fs::write(directory.join(".archive-sha256"), b"0").expect("marker");
    let php = paths::php_binary_path(version, "cli").expect("php path");
    std::fs::create_dir_all(php.parent().expect("php directory")).expect("php directory");
    std::fs::write(&php, format!("#!/bin/sh\n{script}\n")).expect("php");
    std::fs::set_permissions(&php, std::fs::Permissions::from_mode(0o755)).expect("mode");
    let tree = tempfile::tempdir().expect("project tree").keep();
    let stub = tree.join(native_octane::OCTANE_STUB);
    std::fs::create_dir_all(stub.parent().expect("stub directory")).expect("stub directory");
    std::fs::write(
        &stub,
        "{\n\t{$CADDY_GLOBAL_OPTIONS}\n\n\tfrankenphp {\n\t}\n}\n",
    )
    .expect("stub");
    repo.create(
        CreateProjectRequest {
            name: name.into(),
            path: tree.display().to_string(),
            watched_directory_id: None,
            mode: DevMode::Native,
            container_born_on: false,
            octane: true,
        },
        &format!("https://{name}.dev.localhost"),
        version,
    )
    .await
    .expect("create project")
}

/// The server port of a project's row, held by this test process: a
/// program that is not a server the app left.
async fn hold_server_port(
    repo: &SqliteProjectRepository,
    id: &str,
) -> ((u16, u16), std::net::TcpListener) {
    // Reserve both sockets before publishing the pair. Only the server
    // remains occupied when the fixture hands control back to the test.
    let reserve = || {
        std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .expect("reserve a loopback port")
    };
    let held = reserve();
    let admin = reserve();
    let pair = (
        held.local_addr().expect("server address").port(),
        admin.local_addr().expect("admin address").port(),
    );
    assert!(
        repo.try_claim_octane_ports(id, pair.0, pair.1)
            .await
            .expect("claim the reserved pair")
    );
    (pair, held)
}

// The fake `php` is a shell script, made executable through the Unix
// permissions: this test does not compile on Windows.
#[sqlx::test]
async fn a_traded_pair_is_published_only_once_a_server_listens_on_it(pool: SqlitePool) {
    let state = test_state(pool);
    let repo = SqliteProjectRepository::new(state.db.clone());

    // A server that does not start on the new pair gives it back: the
    // row holds no pair, so the project renders to its PHP-FPM and no
    // route reaches the program that took the old one.
    let failing = project_on_a_fake_php(&repo, "failing", "9.95", "exit 3").await;
    let (_, _held) = hold_server_port(&repo, &failing.id).await;
    let failing = state
        .projects
        .service
        .get_project(&failing.id)
        .await
        .expect("project");
    start_native_octane(&state, &failing)
        .await
        .expect_err("no server listens on the new pair");
    let after = state
        .projects
        .service
        .get_project(&failing.id)
        .await
        .expect("project");
    assert_eq!((after.octane_port, after.octane_admin_port), (None, None));
    assert!(after.octane, "Octane stays as the developer set it");

    // A server that listens on the new pair keeps it in the row.
    let listener = tempfile::tempdir()
        .expect("listener")
        .keep()
        .join("listen.py");
    std::fs::write(
        &listener,
        "import socket, sys, time\n\
             held = []\n\
             for argument in sys.argv[1:]:\n\
             \x20   for option in ('--port=', '--admin-port='):\n\
             \x20       if argument.startswith(option):\n\
             \x20           s = socket.socket()\n\
             \x20           s.bind(('127.0.0.1', int(argument[len(option):])))\n\
             \x20           s.listen()\n\
             \x20           held.append(s)\n\
             time.sleep(600)\n",
    )
    .expect("listener");
    let listening = project_on_a_fake_php(
        &repo,
        "listening",
        "9.96",
        &format!("exec python3 '{}' \"$@\"", listener.display()),
    )
    .await;
    let (taken, _held) = hold_server_port(&repo, &listening.id).await;
    let listening = state
        .projects
        .service
        .get_project(&listening.id)
        .await
        .expect("project");
    let started = start_native_octane(&state, &listening).await;
    let after = state
        .projects
        .service
        .get_project(&listening.id)
        .await
        .expect("project");
    state.projects.native_octane.stop(&listening.id).await;
    started.expect("the server listens on the new pair");
    let traded = (
        after.octane_port.expect("server port"),
        after.octane_admin_port.expect("admin port"),
    );
    assert_ne!(traded.0, taken.0);
    assert_ne!(traded.1, taken.0);
}

// The fake `php` is a shell script, made executable through the Unix
// permissions: this test does not compile on Windows.
#[sqlx::test]
async fn a_restart_that_does_not_start_leaves_the_project_to_its_php_fpm(pool: SqlitePool) {
    let state = test_state(pool);
    let repo = SqliteProjectRepository::new(state.db.clone());
    // A server with its pair whose Octane stub went away: its restart,
    // after a change of its PHP version, cannot render its Caddyfile.
    let project = project_on_a_fake_php(&repo, "unstubbed", "9.98", "exit 3").await;
    ensure_octane_ports(&repo, &project.id)
        .await
        .expect("ports");
    std::fs::remove_file(Path::new(&project.path).join(native_octane::OCTANE_STUB))
        .expect("remove the stub");
    let failure = restart_native_octane(&state, &project.id)
        .await
        .expect_err("no Caddyfile, no server");
    assert!(
        matches!(failure, ServiceError::OctaneCaddyfileUnusable { .. }),
        "{failure:?}"
    );
    let after = state
        .projects
        .service
        .get_project(&project.id)
        .await
        .expect("project");
    assert!(after.octane, "Octane stays as the developer set it");
    assert_eq!((after.octane_port, after.octane_admin_port), (None, None));
}

// The fake `php` is a shell script, made executable through the Unix
// permissions, and the fake PHP-FPM a `sleep`: this test does not compile
// on Windows.
#[sqlx::test]
async fn the_servers_on_an_updated_php_start_again_when_its_php_fpm_cannot(pool: SqlitePool) {
    let state = test_state(pool);
    let repo = SqliteProjectRepository::new(state.db.clone());
    // A running PHP-FPM whose binary the update left unable to start,
    // and a server on the same version whose restart is seen through
    // its pair: a server that cannot render its Caddyfile gives it back.
    let child = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .expect("fake PHP-FPM");
    let pid = child.id();
    state.php.running_fpm.write().await.insert(
        paths::version_short("9.94"),
        crate::domain::services::php::model::RunningFpm { child, pid },
    );
    let project = project_on_a_fake_php(&repo, "updated", "9.94", "exit 3").await;
    ensure_octane_ports(&repo, &project.id)
        .await
        .expect("ports");
    std::fs::remove_file(Path::new(&project.path).join(native_octane::OCTANE_STUB))
        .expect("remove the stub");

    let failure =
        crate::commands::services::php::restart_on_version(&state, "9.94", "update").await;
    assert!(
        matches!(
            failure,
            Err(crate::error::AppError::Service(
                ServiceError::VersionNotFound { .. }
            ))
        ),
        "the PHP-FPM failure is the one reported: {failure:?}"
    );
    let after = state
        .projects
        .service
        .get_project(&project.id)
        .await
        .expect("project");
    assert_eq!(
        (after.octane_port, after.octane_admin_port),
        (None, None),
        "the server was started again all the same"
    );
}

#[sqlx::test]
async fn changing_php_after_selection_keeps_the_new_servers_ports(pool: SqlitePool) {
    let state = test_state(pool);
    let repo = SqliteProjectRepository::new(state.db.clone());
    let project = project_on_a_fake_php(&repo, "moved", "9.89", "exit 3").await;
    repo.update_php_version(&project.id, "9.88").await.unwrap();
    let candidates = native_octane_on_version(&state, "9.88").await.unwrap();
    assert_eq!(candidates, std::slice::from_ref(&project.id));

    // The project moved to another installed line after the update selected it.
    repo.update_php_version(&project.id, "9.89").await.unwrap();
    let (port, admin) = ensure_octane_ports(&repo, &project.id).await.unwrap();
    restart_candidates(&state, &candidates, Some("9.88")).await;
    let current = repo.get_by_id(&project.id).await.unwrap();
    assert_eq!(
        (current.octane_port, current.octane_admin_port),
        (Some(port), Some(admin))
    );
    assert!(
        !state
            .project_reconciliation_errors
            .read()
            .await
            .contains_key(&project.id)
    );
}
