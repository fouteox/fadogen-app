use super::*;

#[tokio::test]
async fn a_deposited_shared_member_outlives_an_unanswered_probe() {
    // The fact comes from a network probe that answers "served" when it
    // gets no answer, and the launch pass never even asks: a member
    // already deposited decides, like the cache's (ADR 0025). A Windows
    // host gone offline keeps the Typesense and the Garage it runs.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    let project = create_project(&pool, "keepsmembers", "8.4", None).await;
    write_env("keepsmembers", SHARED_ENV);
    let slug = slug_from_local_url(&project).expect("slug");
    let key = volume_key(&project.id).expect("key");
    for (file_name, volume) in [
        (catalog::project_typesense_file_name(&slug), "typesense"),
        (catalog::project_garage_file_name(&slug), "garage"),
    ] {
        std::fs::write(
            reference_dir.join(file_name),
            member_copy(&slug, &key, volume),
        )
        .unwrap();
    }

    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;
    assert!(pods[0].typesense_member.is_some());
    assert!(pods[0].garage_member.is_some());

    // A `.env` that stops using the services drops the members, whose
    // files the stale-member removal then finds.
    write_env("keepsmembers", "APP_NAME=keepsmembers\n");
    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;
    assert_eq!(pods[0].typesense_member, None);
    assert_eq!(pods[0].garage_member, None);
    let stale: Vec<String> = stale_member_units(&pods, &reference_dir)
        .iter()
        .map(Quadlet::file_name)
        .collect();
    assert_eq!(
        stale,
        [
            format!("fadogen-{slug}-typesense.container"),
            format!("fadogen-{slug}-garage.container"),
        ]
    );
}

#[tokio::test]
async fn a_birth_replayed_by_the_launch_pass_keeps_the_members_it_was_owed() {
    // The creation planned on the pod carrying both services and the
    // birth gesture failed before any copy landed. The launch pass
    // replays that birth under "all served", never asking the network:
    // the token the birth wrote is what still says the pod carries the
    // members (ADR 0025).
    use crate::domain::services::mode::member_owed::{self, SharedMember};
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    let project = create_project(&pool, "owedmembers", "8.4", None).await;
    write_env("owedmembers", SHARED_ENV);
    let slug = slug_from_local_url(&project).expect("slug");
    let key = volume_key(&project.id).expect("key");
    let bulk = || async {
        resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods
    };

    // Without a token the replay would deposit a pod with no member.
    let pods = bulk().await;
    assert_eq!(pods[0].typesense_member, None);
    assert_eq!(pods[0].garage_member, None);

    for member in [SharedMember::Typesense, SharedMember::Garage] {
        member_owed::mark(&reference_dir, &slug, &key, member).unwrap();
    }
    let pods = bulk().await;
    assert!(pods[0].typesense_member.is_some());
    assert!(pods[0].garage_member.is_some());
    // An owed member is decided: a gesture asks nothing about it.
    let asked = undeposited_shared_use(&pool, &reference_dir, &project.id)
        .await
        .unwrap();
    assert!(!asked.any());

    // Once the copy is deposited it decides, and the token is consumed.
    std::fs::write(
        reference_dir.join(catalog::project_garage_file_name(&slug)),
        member_copy(&slug, &key, "garage"),
    )
    .unwrap();
    let pods = bulk().await;
    assert!(pods[0].garage_member.is_some());
    assert!(!member_owed::is_owed(&reference_dir, &slug, &key, SharedMember::Garage).unwrap());
    assert!(member_owed::is_owed(&reference_dir, &slug, &key, SharedMember::Typesense).unwrap());

    // A `.env` that drops the service drops what it was owed with it.
    write_env("owedmembers", "APP_NAME=owedmembers\n");
    let pods = bulk().await;
    assert_eq!(pods[0].typesense_member, None);
    assert!(!member_owed::is_owed(&reference_dir, &slug, &key, SharedMember::Typesense).unwrap());
}

#[tokio::test]
async fn a_birth_marks_only_the_members_its_platform_cannot_serve_natively() {
    use crate::domain::services::mode::member_owed::{self, SharedMember};
    let (_dir, pool, reference_dir) = setup().await;
    let project = create_project(&pool, "marksowed", "8.4", None).await;
    write_env("marksowed", SHARED_ENV);
    let slug = slug_from_local_url(&project).expect("slug");
    let key = volume_key(&project.id).expect("key");
    let owed = |member| member_owed::is_owed(&reference_dir, &slug, &key, member).unwrap();

    // Where both builds are served nothing is owed, nor written.
    mark_owed_members(
        &pool,
        &reference_dir,
        &project.id,
        NativeBuilds::all_served(),
    )
    .await
    .unwrap();
    assert!(!owed(SharedMember::Typesense) && !owed(SharedMember::Garage));
    assert!(!reference_dir.join(".member-owed").exists());

    let no_garage = NativeBuilds {
        garage: false,
        ..NativeBuilds::all_served()
    };
    mark_owed_members(&pool, &reference_dir, &project.id, no_garage)
        .await
        .unwrap();
    assert!(owed(SharedMember::Garage));
    assert!(!owed(SharedMember::Typesense));
}

#[tokio::test]
async fn a_member_copy_a_deleted_project_left_under_the_slug_decides_nothing() {
    // A later project reusing the slug finds the old project's member
    // copy, which the foreign-identity sweep is about to remove. Read
    // as this project's deposit it would consume the token, and a
    // deposit failing afterwards would leave the launch pass neither
    // the copy nor the token. The copy names the volume of the project
    // it belongs to: another identity decides nothing here.
    use crate::domain::services::mode::member_owed::{self, SharedMember};
    let (_dir, pool, reference_dir) = setup().await;
    let project = create_project(&pool, "reusedslug", "8.4", None).await;
    write_env("reusedslug", SHARED_ENV);
    let slug = slug_from_local_url(&project).expect("slug");
    let key = volume_key(&project.id).expect("key");
    std::fs::write(
        reference_dir.join(catalog::project_garage_file_name(&slug)),
        member_copy(&slug, "0ld1dent", "garage"),
    )
    .unwrap();
    member_owed::mark(&reference_dir, &slug, &key, SharedMember::Garage).unwrap();

    let asked = undeposited_shared_use(&pool, &reference_dir, &project.id)
        .await
        .unwrap();
    assert!(!asked.garage, "the token still decides");
    assert!(member_owed::is_owed(&reference_dir, &slug, &key, SharedMember::Garage).unwrap());

    // Without the token the foreign copy leaves the question open.
    member_owed::clear(&reference_dir, &slug, &key, SharedMember::Garage).unwrap();
    let asked = undeposited_shared_use(&pool, &reference_dir, &project.id)
        .await
        .unwrap();
    assert!(asked.garage);
}
