use super::*;

fn watched(id: &str, path: &str) -> WatchedDirectory {
    WatchedDirectory {
        id: id.into(),
        path: path.into(),
        created_at: String::new(),
    }
}

#[test]
fn the_selected_directory_owns_the_reservation_before_the_first_deposit() {
    let dirs = [watched("a", "first"), watched("b", "second")];
    let parent = watched_path(&dirs, "b").unwrap();
    let row = reservation(&parent, "b", "shop", DevMode::Container, true);
    assert_eq!(
        row.path,
        std::path::Path::new("second")
            .join("shop")
            .display()
            .to_string()
    );
    assert_eq!(row.watched_directory_id.as_deref(), Some("b"));
    assert_eq!(row.mode, DevMode::Container);
    assert!(!row.container_born_on);
    assert!(row.octane);
}

#[test]
fn a_removed_directory_cannot_redirect_generation_to_another_tree() {
    assert!(matches!(
        watched_path(&[watched("a", "first")], "gone"),
        Err(ProjectError::NotFound(_))
    ));
}

#[test]
fn replacing_a_pinned_project_can_follow_the_default_again() {
    use registration::version_change;
    let default = Some("8.5");
    assert_eq!(version_change("8.4", "8.5", default), Some(VERSION_DEFAULT));
    assert_eq!(version_change(VERSION_DEFAULT, "8.5", default), None);
    assert_eq!(version_change(VERSION_DEFAULT, "8.4", default), Some("8.4"));
    assert_eq!(version_change("8.4", "8.4", default), None);
    assert_eq!(version_change("8.4", "8.5", None), Some("8.5"));
}
