use super::*;

#[tokio::test]
async fn desired_state_is_preserved_from_the_host_reference_copy() {
    // The [Install] section of the deposited pod file IS the desired
    // state (ADR 0017): a redeposit must preserve what the reference
    // copy says, never re-derive it from the database.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    let kept_on = create_project(&pool, "kept-on", "8.4", None).await;
    let kept_off = create_project(&pool, "kept-off", "8.4", None).await;
    std::fs::write(
        reference_dir.join("fadogen-kept-on.pod"),
        format!(
            "# FadogenProject={}\n[Pod]\nPodName=fadogen-kept-on\n\n[Install]\nWantedBy=default.target\n",
            volume_key(&kept_on.id).unwrap()
        ),
    )
    .unwrap();
    std::fs::write(
        reference_dir.join("fadogen-kept-off.pod"),
        format!(
            "# FadogenProject={}\n[Pod]\nPodName=fadogen-kept-off\n",
            volume_key(&kept_off.id).unwrap()
        ),
    )
    .unwrap();

    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;

    let by_slug = |slug: &str| pods.iter().find(|p| p.slug == slug).unwrap();
    assert!(by_slug("kept-on").enabled);
    assert!(!by_slug("kept-off").enabled);
}

#[tokio::test]
async fn a_ghost_copy_of_a_reused_slug_never_hands_over_its_desired_state() {
    // A project deleted in Native mode leaves its reference files until
    // the next Container reconciliation; a new project reusing the
    // freed hostname must not inherit the ghost's [Install], the
    // deposited file pins the project identity (# FadogenProject=<key>),
    // and a copy carrying another identity (or none) reads as
    // never-deposited: the birth rule applies (review of PR #63).
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    let watched = create_watched_directory(&pool).await;
    let reborn = create_project(&pool, "reborn", "8.4", Some(watched)).await;
    // The ghost was switched ON under another identity.
    std::fs::write(
        reference_dir.join("fadogen-reborn.pod"),
        "# FadogenProject=deadbeef\n[Pod]\nPodName=fadogen-reborn\n\n[Install]\nWantedBy=default.target\n",
    )
    .unwrap();

    // The ghost's copy is not THIS project's: it records no desired
    // state for it, so nothing is owed and no pod is resolved.
    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;
    assert!(pods.is_empty());
    assert!(
        !project_is_switched_on(
            &reference_dir,
            "reborn",
            &volume_key(&reborn.id).expect("usable id"),
        )
        .unwrap(),
        "the ghost's [Install] belongs to the ghost"
    );

    // Its own birth gesture is what births it, on, and from its own
    // intent alone.
    SqliteProjectRepository::new(pool.clone())
        .set_container_born_on(&reborn.id, true)
        .await
        .unwrap();
    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;
    assert!(pods.iter().find(|p| p.slug == "reborn").unwrap().enabled);
}

#[tokio::test]
async fn a_first_deposit_follows_the_durable_birth_flag_alone() {
    // No reference copy: first deposit. The durable flag IS the intent
    // a gesture recorded, a project the gesture switched OFF is
    // resolved off, one it switched ON is resolved on, and a project
    // no gesture ever touched is not resolved at all: the app never
    // births a pod by itself (ADR 0017, ADR 0025).
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    let watched = create_watched_directory(&pool).await;
    create_project(&pool, "detected", "8.4", Some(watched.clone())).await;
    let standalone = create_project(&pool, "standalone", "8.4", None).await;
    let repo = SqliteProjectRepository::new(pool.clone());
    repo.set_container_born_on(&standalone.id, true)
        .await
        .expect("record the birth gesture");
    let fadogenborn = repo
        .create(
            CreateProjectRequest {
                name: "fadogenborn".to_string(),
                path: existing_project_path("fadogenborn"),
                watched_directory_id: Some(watched),
                mode: DevMode::Container,
                container_born_on: false,
                octane: false,
            },
            "https://fadogenborn.dev.localhost",
            "8.4",
        )
        .await
        .expect("create project");
    // The birth gesture is the flag's only writer and bumps the
    // revision: a flag without a revision no longer exists (review of
    // PR #63).
    repo.set_container_born_on(&fadogenborn.id, true)
        .await
        .expect("record the birth gesture");

    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;

    // "detected" carries no gesture and no copy: nothing is owed for
    // it, and no port is allocated behind the user's back.
    assert!(pods.iter().all(|pod| pod.slug != "detected"));
    let by_slug = |slug: &str| pods.iter().find(|p| p.slug == slug).unwrap();
    assert!(by_slug("standalone").enabled);
    assert!(by_slug("fadogenborn").enabled);
}
