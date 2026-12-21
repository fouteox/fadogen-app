use super::*;

#[test]
fn an_invalid_deletion_cannot_corrupt_a_pending_identity() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    write_deletion_tombstone(path, "shop", "deadbeef").unwrap();
    for (slug, key) in [
        ("shop", ""),
        ("shop", "ABC"),
        ("shop", "abc\ndef"),
        ("bad name", "abcd"),
    ] {
        let error = write_deletion_tombstone(path, slug, key).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    }
    assert_eq!(
        std::fs::read_to_string(path.join("fadogen-shop.tombstone")).unwrap(),
        "deadbeef"
    );
    assert_eq!(std::fs::read_dir(path).unwrap().count(), 1);
}

#[test]
fn consuming_one_deletion_preserves_the_next_owner_of_the_same_slug() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    for key in ["first", "second", "first"] {
        write_deletion_tombstone(path, "shop", key).unwrap();
    }
    let file = path.join("fadogen-shop.tombstone");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "first\nsecond");
    clear_deletion_tombstone_key(path, "shop", "first").unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "second");
    clear_deletion_tombstone_key(path, "shop", "second").unwrap();
    assert!(!file.try_exists().unwrap());
}

#[test]
fn a_malformed_deletion_keeps_the_whole_batch_pending() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("fadogen-shop.tombstone");
    std::fs::write(&file, "deadbeef\nbad key").unwrap();
    assert!(
        matches!(deletion_tombstones(dir.path()), Err(ServiceError::InitFailed(message)) if message.contains("malformed tombstone"))
    );
    assert_eq!(std::fs::read_to_string(file).unwrap(), "deadbeef\nbad key");
}
