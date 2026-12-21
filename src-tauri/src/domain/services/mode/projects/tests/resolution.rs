use super::*;

#[tokio::test]
async fn resolves_slug_php_port_and_units_from_the_database() {
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    let created = create_project(&pool, "myapp", VERSION_DEFAULT, None).await;

    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;

    assert_eq!(pods.len(), 1);
    let pod = &pods[0];
    // The slug comes from the hostname of the local URL, not the name.
    assert_eq!(pod.slug, "myapp");
    assert_eq!(pod.path, Path::new(&existing_project_path("myapp")));
    // The `default` sentinel resolved to the concrete default version.
    assert_eq!(pod.image, catalog::frankenphp_image("8.4").unwrap());
    assert_eq!(pod.image.tag, "8.4.28-frankenphp-v5.2.4");
    // The port was allocated in the high range and persisted (ADR 0014).
    assert!(CONTAINER_PORT_RANGE.contains(&pod.container_port));
    let persisted = SqliteProjectRepository::new(pool.clone())
        .get_by_id(&created.id)
        .await
        .unwrap()
        .container_port;
    assert_eq!(persisted, Some(pod.container_port));
    // The Units are the project's pod and its member.
    let names: Vec<String> = pod.units().iter().map(Quadlet::file_name).collect();
    assert_eq!(names, ["fadogen-myapp.pod", "fadogen-myapp-php.container"]);
    assert_eq!(pod.pod_service(), "fadogen-myapp-pod.service");
}

#[tokio::test]
async fn webroot_resolution_tracks_the_project_directory_layout() {
    let (dir, pool, reference_dir) = setup().await;
    let tree = dir.path().join("My Projects/root-app");
    std::fs::create_dir_all(&tree).unwrap();
    std::fs::write(tree.join("index.php"), "<?php echo 'root';").unwrap();
    let project = SqliteProjectRepository::new(pool.clone())
        .create(
            CreateProjectRequest {
                name: "root-app".into(),
                path: tree.to_string_lossy().into_owned(),
                watched_directory_id: None,
                mode: DevMode::Container,
                container_born_on: false,
                octane: false,
            },
            "https://root-app.dev.localhost",
            "8.4",
        )
        .await
        .unwrap();
    // The bulk resolution only births a pod a gesture asked for
    // (ADR 0017).
    SqliteProjectRepository::new(pool.clone())
        .set_container_born_on(&project.id, true)
        .await
        .unwrap();

    // A file named public is not a document-root directory.
    for public_file in [false, true] {
        if public_file {
            std::fs::write(tree.join("public"), "not a directory").unwrap();
        }
        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;
        let php = catalog::project_php(&pods[0].spec());
        let root = php
            .environment
            .iter()
            .find(|env| env.key == "CADDY_SERVER_ROOT")
            .unwrap();
        assert_eq!(
            root.value,
            format!("\"{}\"", Platform::current().machine_path(&tree).unwrap())
        );
        mark_applied(&reference_dir, &pods[0]).unwrap();
        assert!(pods_needing_reconciliation(&pods, &reference_dir).is_empty());
    }

    std::fs::remove_file(tree.join("public")).unwrap();
    std::fs::create_dir(tree.join("public")).unwrap();
    std::fs::write(tree.join("public/index.php"), "<?php echo 'public';").unwrap();
    // The next single-project gesture reads the changed layout again.
    let pod = resolve_project_pod(
        &pool,
        &php_root(&reference_dir),
        &reference_dir,
        &project.id,
        true,
        None,
        NativeBuilds::all_served(),
    )
    .await
    .unwrap();
    let php = catalog::project_php(&pod.spec());
    let root = php
        .environment
        .iter()
        .find(|env| env.key == "CADDY_SERVER_ROOT")
        .unwrap();
    assert_eq!(
        root.value,
        format!(
            "\"{}\"",
            Platform::current()
                .machine_path(&tree.join("public"))
                .unwrap()
        )
    );
    assert_eq!(pods_needing_reconciliation(&[pod], &reference_dir).len(), 1);
}

#[tokio::test]
async fn user_php_settings_reach_the_resolved_pod() {
    // A memory_limit raised in native mode survives the switch
    // (issue #56): the resolution reads the version's php.ini under the
    // injected settings root, and the PHP member derives its PHP_*
    // variables from it. Without any php.ini, the defaults apply.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    create_project(&pool, "phpini", "8.4", None).await;

    let root = php_root(&reference_dir);
    // The platform-aware join, so the fixture exercises the production
    // layout everywhere (Windows prefixes the version with `php`).
    let version_dir = crate::infra::paths::php_config_dir_in(&root, "8.4");
    std::fs::create_dir_all(&version_dir).unwrap();
    std::fs::write(
        version_dir.join("php.ini"),
        "memory_limit=512M\nupload_max_filesize=128M\n",
    )
    .unwrap();

    let pods = resolve_project_pods(&pool, &reference_dir, &root)
        .await
        .unwrap()
        .pods;
    assert_eq!(pods[0].php_config.memory_limit, 512);
    assert_eq!(pods[0].php_config.upload_max_filesize, 128);
    let rendered = pods[0]
        .units()
        .iter()
        .map(crate::domain::units::quadlet::Quadlet::render)
        .collect::<String>();
    assert!(
        rendered.contains("Environment=PHP_MEMORY_LIMIT=512M\n"),
        "missing derived PHP_MEMORY_LIMIT in:\n{rendered}"
    );
}

#[tokio::test]
async fn resolves_a_single_project_pod_with_the_desired_state_forced() {
    // The toggle IS the desired-state gesture (ADR 0017): the single
    // resolution takes the target state instead of reading the reference
    // copy, so the rendered pod drops (or gains) its [Install] section
    // even when the copy still records the opposite.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    let created = create_project(&pool, "solo", "8.4", None).await;
    std::fs::write(
        reference_dir.join("fadogen-solo.pod"),
        "[Pod]\nPodName=fadogen-solo\n\n[Install]\nWantedBy=default.target\n",
    )
    .unwrap();

    let pod = resolve_project_pod(
        &pool,
        &php_root(&reference_dir),
        &reference_dir,
        &created.id,
        false,
        None,
        NativeBuilds::all_served(),
    )
    .await
    .unwrap();

    assert_eq!(pod.slug, "solo");
    assert!(!pod.enabled);
    // The rendered pod follows the forced state, not the copy.
    let rendering = pod
        .units()
        .iter()
        .map(Quadlet::render)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!rendering.contains("[Install]"));
    // The port was allocated and persisted like the bulk resolution does.
    assert!(CONTAINER_PORT_RANGE.contains(&pod.container_port));

    let pod = resolve_project_pod(
        &pool,
        &php_root(&reference_dir),
        &reference_dir,
        &created.id,
        true,
        None,
        NativeBuilds::all_served(),
    )
    .await
    .unwrap();
    assert!(pod.enabled);
    assert!(pod.units()[0].render().contains("[Install]"));
}

#[tokio::test]
async fn compiled_laravel_needs_no_php_and_preserves_a_developers_environment() {
    for (manifest, content, role, command) in [
        (
            "go.mod",
            include_str!("../../../../projects/fixtures/go.mod"),
            "go",
            "go run .",
        ),
        (
            "Cargo.toml",
            include_str!("../../../../projects/fixtures/Cargo.toml"),
            "rust",
            "cargo run -- serve",
        ),
    ] {
        let (dir, pool, reference) = setup().await;
        let tree = dir.path().join("My Projects/shop");
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::write(tree.join(manifest), content).unwrap();
        std::fs::write(
            tree.join(".env.example"),
            "APP_KEY=\nAPP_URL=\nDB_CONNECTION=mysql\n",
        )
        .unwrap();
        let project = SqliteProjectRepository::new(pool.clone())
            .create(
                CreateProjectRequest {
                    name: "shop".into(),
                    path: tree.to_string_lossy().into_owned(),
                    watched_directory_id: None,
                    mode: DevMode::Container,
                    container_born_on: true,
                    octane: false,
                },
                "https://shop.dev.localhost",
                "7.4",
            )
            .await
            .unwrap();
        let pods = resolve_project_pods(&pool, &reference, &php_root(&reference))
            .await
            .unwrap()
            .pods;
        assert_eq!(pods.len(), 1);
        let pod = &pods[0];
        let units = pod.units();
        assert_eq!(units.len(), 3);
        assert_eq!(
            units[2].file_name(),
            format!("fadogen-shop-{role}.container")
        );
        let Unit::Container(app) = &units[2] else {
            panic!("missing server")
        };
        assert_eq!(app.exec.as_deref(), Some(command));
        assert!(app.restart.is_none());
        assert_eq!(app.working_dir.as_deref(), Some(pod.mount.path.as_str()));
        assert!(pod.database.is_none());
        let env = tree.join(".env");
        assert!(!env.exists());
        assert!(seed_compiled_env(pod).unwrap());
        let contents = std::fs::read_to_string(&env).unwrap();
        assert!(contents.contains("APP_KEY=base64:"));
        assert!(contents.contains("APP_URL=https://shop.dev.localhost"));
        std::fs::write(&env, "APP_KEY=mine\n").unwrap();
        assert!(!seed_compiled_env(pod).unwrap());
        assert_eq!(std::fs::read_to_string(&env).unwrap(), "APP_KEY=mine\n");
        let inputs = native_plan_inputs(&pool, &reference, &project.id)
            .await
            .unwrap();
        assert_eq!(inputs.php_version, VERSION_DEFAULT);
    }
}
