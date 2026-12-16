use super::*;

#[tokio::test]
async fn the_proxied_reverb_resolves_to_the_native_port_in_plain_http() {
    // The generation writes the Proxy local's name, which a pod neither
    // resolves nor trusts a certificate from: the member joins the
    // native server itself, so the resolution reads the port that
    // server actually listens on.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    create_project(&pool, "broadcaster", "8.4", None).await;
    write_env(
        "broadcaster",
        "REVERB_HOST=reverb.dev.localhost\nREVERB_PORT=443\nREVERB_SCHEME=https\n",
    );
    register_reverb(&pool, 8081).await;

    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;
    assert_eq!(
        pods[0].reverb,
        Some(SharedReverb {
            port: 8081,
            scheme: "http".into(),
        })
    );
}

#[tokio::test]
async fn the_shared_native_services_of_an_env_travel_into_the_pod() {
    // Typesense and Garage keep the port their `.env` carries, the
    // generation wrote the native one, so the resolution only has to
    // carry what the derivation found.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    create_project(&pool, "shared", "8.4", None).await;
    write_env(
        "shared",
        "SCOUT_DRIVER=typesense\nTYPESENSE_HOST=127.0.0.1\nTYPESENSE_PORT=8108\n\
         AWS_ENDPOINT=http://127.0.0.1:3900\n",
    );

    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;
    assert!(pods[0].typesense);
    assert_eq!(
        pods[0].s3_endpoint,
        Some(SharedEndpoint {
            scheme: "http".into(),
            port: Some(3900),
            path: String::new(),
        })
    );
}

#[tokio::test]
async fn a_platform_without_the_native_builds_gives_the_pod_both_members() {
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    let project = create_project(&pool, "sharedmembers", "8.4", None).await;
    write_env("sharedmembers", SHARED_ENV);

    let php_root = php_root(&reference_dir);
    let resolve = |builds| {
        resolve_project_pod(
            &pool,
            &php_root,
            &reference_dir,
            &project.id,
            true,
            None,
            builds,
        )
    };
    let pod = resolve(no_shared_build()).await.unwrap();
    assert_eq!(
        pod.typesense_member,
        Some(ProjectTypesense {
            image: catalog::typesense_image(),
            port: 8109,
        })
    );
    assert_eq!(
        pod.garage_member,
        Some(ProjectGarage {
            image: catalog::garage_image(),
            bucket: Some("shared".into()),
        })
    );
    assert_eq!(
        pod.garage_start_timeout(),
        std::time::Duration::from_secs(90)
    );

    // The same project where both builds are served: no member, and the
    // pod the gateway tests already describe.
    let pod = resolve(NativeBuilds::all_served()).await.unwrap();
    assert_eq!(pod.typesense_member, None);
    assert_eq!(pod.garage_member, None);
    assert!(pod.garage_start_timeout().is_zero());
    assert_eq!(pod.units().len(), 2);
}

#[tokio::test]
async fn a_gesture_only_asks_about_the_services_it_has_no_member_for() {
    let (_dir, pool, reference_dir) = setup().await;
    let project = create_project(&pool, "asksbuilds", "8.4", None).await;
    write_env("asksbuilds", SHARED_ENV);
    let slug = slug_from_local_url(&project).expect("slug");

    let asked = undeposited_shared_use(&pool, &reference_dir, &project.id)
        .await
        .unwrap();
    assert_eq!(
        asked,
        SharedUse {
            typesense: true,
            garage: true,
        }
    );

    // A deposited member has already decided: nothing is asked of it.
    std::fs::write(
        reference_dir.join(catalog::project_typesense_file_name(&slug)),
        member_copy(&slug, &volume_key(&project.id).expect("key"), "typesense"),
    )
    .unwrap();
    let asked = undeposited_shared_use(&pool, &reference_dir, &project.id)
        .await
        .unwrap();
    assert_eq!(
        asked,
        SharedUse {
            typesense: false,
            garage: true,
        }
    );

    // A project that uses neither asks nothing at all.
    write_env("asksbuilds", "APP_NAME=asksbuilds\n");
    let asked = undeposited_shared_use(&pool, &reference_dir, &project.id)
        .await
        .unwrap();
    assert!(!asked.any());
}

#[tokio::test]
async fn moving_the_native_reverb_port_changes_what_the_pod_runs_with() {
    // Only recreating a container propagates a pinned variable, so the
    // question a port move raises is whether the pods still run the
    // current rendering. Reverb's port is read from the installed
    // service, so moving it does change it, which is what
    // [`port_change_reaches_pods`] answers for the gesture.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    create_project(&pool, "mover", "8.4", None).await;
    write_env("mover", "REVERB_HOST=reverb.dev.localhost\n");
    register_reverb(&pool, 8080).await;

    let resolve = async || {
        resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods
    };
    let before = resolve().await;
    crate::domain::services::reverb::repository::update_config(&pool, 8081, true)
        .await
        .unwrap();
    let after = resolve().await;

    assert_ne!(before[0].reverb, after[0].reverb);
    let follows = pods_following(ServiceId::Reverb).expect("pods follow Reverb");
    assert!(follows(&after[0]));
    // Typesense and Garage keep the port their project's `.env`
    // carries, so nothing a pod runs with follows their service row.
    assert!(pods_following(ServiceId::Typesense).is_none());
    assert!(pods_following(ServiceId::Garage).is_none());
}

#[tokio::test]
async fn a_proxied_reverb_without_an_installed_server_pins_nothing() {
    // No installed Reverb, no port to join it on: the `.env` is left
    // alone rather than pinned to a guess.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    create_project(&pool, "silent", "8.4", None).await;
    write_env("silent", "REVERB_HOST=reverb.dev.localhost\n");

    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;
    assert_eq!(pods[0].reverb, None);
}
