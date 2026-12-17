use super::native_site_tests::{free_port, project, serve_site};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "Cold toolchain installation in an isolated hosted runner profile"]
async fn cold_laravel_starters() {
    use crate::infra::paths;
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    paths::init_test_app_data_dir(home.join("app"));
    super::pki::ensure_certs_generated().unwrap();
    for tool in ["rustup", "rustc", "cargo", "go", "laravel"] {
        assert!(which::which(tool).is_err(), "{tool} is already installed");
    }
    let root = PathBuf::from(std::env::var_os("FADOGEN_STARTER").unwrap());
    qualify_starter(&root).await;
}

#[test]
fn vite_publishes_localhost_and_keeps_the_url_of_the_project() {
    use crate::commands::project_processes::starter_command;
    use crate::domain::projects::processes::plan::{Command, Process};
    let root = tempfile::tempdir().unwrap();
    crate::infra::paths::init_test_app_data_dir(tempfile::tempdir().unwrap().keep());
    super::pki::ensure_certs_generated().unwrap();
    let app = project(root.path());
    for (name, vite) in [
        ("dev:vite", true),
        ("dev:vite", false),
        ("dev:server", false),
    ] {
        let process = Process {
            name: name.into(),
            command: Command::Npm(name.into()),
            server: name == "dev:server",
            vite,
        };
        let cmd = starter_command(&app, &process, "/bin".as_ref(), None).unwrap();
        let url = cmd.get_envs().find(|(key, _)| *key == "APP_URL").unwrap().1;
        assert_eq!(url, Some(app.local_url.as_ref()), "{name}");
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(args.contains(&"--config".as_ref()), vite, "{args:?}");
        let config = Path::new(args.last().unwrap());
        assert_eq!(config.is_file(), vite, "{args:?}");
    }
}

async fn qualify_starter(root: &Path) {
    use crate::commands::project_processes::{process_path, starter_command};
    use crate::domain::projects::{
        processes::{Status, Supervisor, plan},
        server,
    };
    use crate::infra::{http::reqwest, paths};
    let mut app = project(root);
    app.server = server::detect(root).await.unwrap();
    let path = process_path(&app).await.unwrap();
    let manifest = std::fs::read_to_string(root.join("package.json")).unwrap();
    let plan = plan::plan(app.server, Some(&manifest)).unwrap();
    let port = free_port();
    let https = free_port();
    app.process_port = Some(port);
    let site = format!(
        "https://site.dev.localhost:{https} {{\n    tls `{}` `{}`\n    {}\n}}\n",
        paths::server_cert_path().unwrap().display(),
        paths::server_key_path().unwrap().display(),
        super::caddyfile::native_upstream(&app, false)
            .unwrap()
            .unwrap()
    );
    let dir = tempfile::tempdir().unwrap();
    let (_, _caddy) = serve_site(dir.path(), https, &site).await;
    let ca = std::fs::read(paths::ca_cert_path().unwrap()).unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .add_root_certificate(reqwest::Certificate::from_pem(&ca).unwrap())
        .resolve("site.dev.localhost", ([127, 0, 0, 1], 0).into())
        .build()
        .unwrap();
    let url = format!("{}:{https}/", app.local_url);
    let supervisor = Supervisor::default();
    for entry in plan
        .iter()
        .filter(|entry| entry.server || entry.name == "dev:vite")
    {
        let assigned = entry.server.then_some(port);
        let mut cmd = starter_command(&app, entry, &path, assigned).unwrap();
        supervisor.identify(&mut cmd).await.unwrap();
        supervisor
            .start(&app.id, &entry.name, cmd, assigned)
            .unwrap();
    }
    let waiting = client.get(&url).send().await.unwrap();
    assert_eq!(waiting.status(), 502);
    assert!(waiting.text().await.unwrap().contains("Compiling"));
    let deadline = Instant::now() + Duration::from_secs(20 * 60);
    loop {
        let views = supervisor.views(&app.id);
        for view in &views {
            assert!(
                !matches!(view.status, Status::Exited { .. })
                    && !view
                        .output
                        .iter()
                        .any(|line| line.contains("[nodemon] app crashed")
                            || line.contains("booting the application failed"))
                    && Instant::now() < deadline,
                "{} {:?}: {:?}",
                view.name,
                view.status,
                view.output
            );
        }
        if views
            .iter()
            .any(|v| v.name == "dev:server" && v.status == Status::Running)
            && root.join("public/hot").exists()
        {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let page = client.get(&url).send().await.unwrap();
    let status = page.status();
    let body = page.text().await.unwrap();
    assert!(
        status.is_success(),
        "{status} {}",
        body.chars().take(500).collect::<String>()
    );
    let hot = std::fs::read_to_string(root.join("public/hot")).unwrap();
    let asset = format!("{}/@vite/client", hot.trim().trim_end_matches('/'));
    assert!(
        asset.starts_with("https://localhost:") && body.contains(&asset),
        "{asset} missing from the starter page"
    );
    let script = client
        .get(asset)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert!(script.text().await.unwrap().contains("createHotContext"));
    supervisor.stop_all().await;
}
