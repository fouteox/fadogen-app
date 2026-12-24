use super::*;
use crate::shared::test_exec::is_isolated_child;

/// `certutil` is optional (ADR 0027). A child process with an empty `PATH` has
/// neither certutil nor pkexec, so nothing here reaches the trust store of the
/// machine: what the setup must reach is the authority, then the elevation.
#[test]
fn the_setup_goes_on_without_certutil() {
    const ROOT: &str = "FADOGEN_TEST_PKI_ROOT";
    let dir = tempfile::tempdir().unwrap();
    let empty = dir.path().join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    if !is_isolated_child(|child| {
        child
            .env("PATH", &empty)
            .env("HOME", dir.path())
            .env(ROOT, dir.path());
    }) {
        return;
    }
    let root = std::path::PathBuf::from(std::env::var(ROOT).unwrap());
    paths::init_test_app_data_dir(root.join("data"));
    let caddy = root.join("caddy");
    std::fs::write(&caddy, "").unwrap();
    assert!(!nss::is_certutil_available());

    let outcome = ensure_pki_ready(&caddy);

    assert!(
        paths::ca_cert_path().unwrap().exists(),
        "the setup stopped before creating the local authority: {outcome:?}"
    );
    assert!(
        !outcome.is_err_and(|e| e.to_string().contains("certutil")),
        "certutil is optional"
    );
}
