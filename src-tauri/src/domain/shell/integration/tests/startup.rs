use super::*;

#[test]
fn appends_the_block_after_the_user_content() {
    assert_eq!(
        with_source_line("export FOO=bar\n", LINE),
        Some(format!("export FOO=bar\n\n{BLOCK}"))
    );
    assert_eq!(with_source_line("", LINE), Some(BLOCK.to_string()));
}

#[test]
fn a_final_block_needs_no_write() {
    let content = format!("export FOO=bar\n\n{BLOCK}\n");
    assert_eq!(with_source_line(&content, LINE), None);
}

/// A PATH change added below the block, `brew shellenv` for one,
/// would put another PHP ahead of the shim.
#[test]
fn moves_the_block_back_to_the_end() {
    let content = format!("{BLOCK}eval \"$(brew shellenv)\"\n");
    assert_eq!(
        with_source_line(&content, LINE),
        Some(format!("eval \"$(brew shellenv)\"\n\n{BLOCK}"))
    );
}

#[test]
fn a_leftover_marker_never_consumes_the_users_next_command() {
    let content = format!("{FADOGEN_MARKER}\nexport KEEP_ME=yes\n");
    let updated = with_source_line(&content, LINE).unwrap();
    assert_eq!(updated, format!("export KEEP_ME=yes\n\n{BLOCK}"));
    assert_eq!(with_source_line(&updated, LINE), None);
}

#[test]
fn replaces_the_block_of_another_build() {
    let content = format!("{}alias ll='ls -l'\n", BLOCK.replace("/app/", "/dev/"));
    assert_eq!(
        with_source_line(&content, LINE),
        Some(format!("alias ll='ls -l'\n\n{BLOCK}"))
    );
}

/// A `# Fadogen` comment of the user's own is not the generated block.
#[test]
fn keeps_a_user_comment_that_names_fadogen() {
    let content = "# Fadogen\n. ~/fadogen-tools.sh\n";
    assert_eq!(
        with_source_line(content, LINE),
        Some(format!("{content}\n{BLOCK}"))
    );
}

/// A dotfile manager owns the file: the user adds the line to the
/// target, which is read through the link.
#[test]
fn a_symlinked_startup_file_is_warned_about_until_its_target_holds_the_line() {
    let temp = TempDir::new().unwrap();
    let target = temp.path().join("dotfiles-zshrc");
    let rc = temp.path().join(".zshrc");
    std::fs::write(&target, "managed\n").unwrap();
    std::os::unix::fs::symlink(&target, &rc).unwrap();

    let warnings = Vec::from_iter(add_source_line(&rc, LINE).unwrap());

    assert_eq!(std::fs::read_to_string(&target).unwrap(), "managed\n");
    assert_eq!(
        warnings,
        vec![ShellWarning {
            path: Some(rc.clone()),
            line: LINE.into(),
            reason: ShellWarningReason::Symlink,
        }]
    );
    assert_eq!(outstanding(&warnings, None), warnings);

    std::fs::write(&target, format!("managed\n{LINE}\n")).unwrap();
    assert_eq!(outstanding(&warnings, None), vec![]);
}

#[test]
/// Skipped rather than failed, so the next startup file, `.zshrc`
/// after `.zprofile`, is still configured.
fn an_unreadable_startup_file_is_skipped_untouched() {
    let temp = TempDir::new().unwrap();
    let rc = temp.path().join(".profile");
    std::fs::write(&rc, b"caf\xe9\n").unwrap();

    let warning = add_source_line(&rc, LINE).unwrap().unwrap();
    assert!(matches!(
        warning.reason,
        ShellWarningReason::Unreadable { .. }
    ));
    assert_eq!(std::fs::read(&rc).unwrap(), b"caf\xe9\n");
}

/// The backup taken before the write lands in the app data.
#[test]
fn a_read_only_startup_file_is_skipped_untouched() {
    use std::os::unix::fs::PermissionsExt;
    if !permissions_refuse_writes() {
        return;
    }
    app_data();
    let temp = TempDir::new().unwrap();
    let rc = temp.path().join(".zprofile");
    std::fs::write(&rc, "export FOO=bar\n").unwrap();
    std::fs::set_permissions(&rc, std::fs::Permissions::from_mode(0o444)).unwrap();

    let warning = add_source_line(&rc, LINE).unwrap().unwrap();
    assert!(matches!(
        warning.reason,
        ShellWarningReason::Unwritable { .. }
    ));
    assert_eq!(std::fs::read_to_string(&rc).unwrap(), "export FOO=bar\n");
}

#[test]
fn creates_a_missing_startup_file() {
    let temp = TempDir::new().unwrap();
    let rc = temp.path().join(".zprofile");

    assert_eq!(add_source_line(&rc, LINE).unwrap(), None);

    assert_eq!(std::fs::read_to_string(&rc).unwrap(), BLOCK);
}
