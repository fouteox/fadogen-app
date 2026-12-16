use super::*;

const VOLUME: &str = "fadogen-shop-a1b2c3d4-mariadb12-data";

#[test]
fn a_token_is_read_back_for_its_member_alone() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        of_project(dir.path(), "shop", "a1b2c3d4").unwrap(),
        CopyDue::default(),
        "no directory means nothing is due"
    );

    mark(dir.path(), VOLUME, CopyMember::Database).unwrap();

    assert_eq!(
        of_project(dir.path(), "shop", "a1b2c3d4").unwrap(),
        CopyDue {
            database: true,
            cache: false
        }
    );
}

#[test]
fn a_token_never_answers_for_another_project() {
    // `shop` under another identity, and a project whose slug extends
    // this one's: neither reads the token.
    let dir = tempfile::tempdir().unwrap();
    mark(dir.path(), VOLUME, CopyMember::Database).unwrap();

    for (slug, key) in [("shop", "ffffffff"), ("shop-a1b2c3d4", "mariadb12")] {
        assert_eq!(
            of_project(dir.path(), slug, key).unwrap(),
            CopyDue::default(),
            "{slug} {key}"
        );
    }
}

#[test]
fn a_member_consumes_its_own_tokens_whatever_engine_they_were_written_for() {
    let dir = tempfile::tempdir().unwrap();
    mark(dir.path(), VOLUME, CopyMember::Database).unwrap();
    mark(
        dir.path(),
        "fadogen-shop-a1b2c3d4-mysql8-data",
        CopyMember::Database,
    )
    .unwrap();
    mark(
        dir.path(),
        "fadogen-shop-a1b2c3d4-redis8-data",
        CopyMember::Cache,
    )
    .unwrap();

    clear(dir.path(), "shop", "a1b2c3d4", CopyMember::Database).unwrap();

    assert_eq!(
        of_project(dir.path(), "shop", "a1b2c3d4").unwrap(),
        CopyDue {
            database: false,
            cache: true
        }
    );
}

#[test]
fn the_orphan_sweep_removes_the_tokens_of_a_project_that_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    mark(dir.path(), VOLUME, CopyMember::Database).unwrap();
    mark(
        dir.path(),
        "fadogen-gone-e5f6a7b8-redis8-data",
        CopyMember::Cache,
    )
    .unwrap();
    let living = std::collections::HashMap::from([("shop".to_string(), "a1b2c3d4".to_string())]);

    assert!(remove_orphans(dir.path(), &living).unwrap());

    assert!(of_project(dir.path(), "shop", "a1b2c3d4").unwrap().database);
    assert_eq!(
        of_project(dir.path(), "gone", "e5f6a7b8").unwrap(),
        CopyDue::default()
    );
    assert!(!remove_orphans(dir.path(), &living).unwrap());
}
