use super::*;

/// The homes of a user whose directory is `home`, without any XDG variable.
fn homes(home: &Path) -> Homes {
    Homes {
        home: home.to_path_buf(),
        config: home.join(".config"),
        data: home.join(".local/share"),
    }
}

fn firefox_profile(home: &Path, profiles: &str, name: &str) -> PathBuf {
    let profile = home.join(profiles).join(name);
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::write(profile.join("cert9.db"), "").unwrap();
    profile
}

#[test]
fn every_firefox_profile_is_found_however_firefox_is_installed_and_named() {
    let dir = tempfile::tempdir().unwrap();
    let mut expected: Vec<_> = [
        (".mozilla/firefox", "abcd.default-release"),
        (".mozilla/firefox", "a profile the user named"),
        (".config/mozilla/firefox", "efgh.default"),
        ("snap/firefox/common/.mozilla/firefox", "ijkl.default"),
        (
            "snap/firefox/common/.config/mozilla/firefox",
            "mnop.default",
        ),
        (
            ".var/app/org.mozilla.firefox/.mozilla/firefox",
            "qrst.default",
        ),
        (
            ".var/app/org.mozilla.firefox/config/mozilla/firefox",
            "uvwx.default",
        ),
    ]
    .map(|(profiles, name)| firefox_profile(dir.path(), profiles, name))
    .to_vec();
    // What Firefox keeps beside its profiles holds no database.
    std::fs::create_dir_all(dir.path().join(".mozilla/firefox/Crash Reports")).unwrap();

    let mut found = homes(dir.path()).firefox();

    found.sort();
    expected.sort();
    assert_eq!(found, expected);
}

#[test]
fn chromium_opens_its_former_database_when_there_is_one_and_the_xdg_one_otherwise() {
    let dir = tempfile::tempdir().unwrap();
    let homes = homes(dir.path());
    assert_eq!(
        homes.chromium(),
        [dir.path().join(".local/share/pki/nssdb")]
    );

    let former = dir.path().join(".pki/nssdb");
    std::fs::create_dir_all(&former).unwrap();
    assert_eq!(homes.chromium(), [former]);
}

#[test]
fn the_sandboxed_chromium_browsers_the_user_has_keep_a_database_of_their_own() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    std::fs::create_dir_all(home.join("snap/chromium/current")).unwrap();
    std::fs::create_dir_all(home.join(".var/app/com.google.Chrome")).unwrap();
    std::fs::create_dir_all(home.join(".var/app/com.brave.Browser/.pki/nssdb")).unwrap();

    assert_eq!(
        homes(home).chromium(),
        [
            home.join("snap/chromium/current/.local/share/pki/nssdb"),
            home.join(".var/app/com.google.Chrome/data/pki/nssdb"),
            home.join(".var/app/com.brave.Browser/.pki/nssdb"),
            home.join(".local/share/pki/nssdb"),
        ]
    );
}

fn authority(path: &Path) -> String {
    let mut params = rcgen::CertificateParams::default();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, CA_NAME);
    let certificate = params
        .self_signed(&rcgen::KeyPair::generate().unwrap())
        .unwrap()
        .pem();
    std::fs::write(path, &certificate).unwrap();
    certificate
}

#[test]
fn the_browsers_follow_the_authority_from_one_launch_to_the_next() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let homes = homes(&home);
    let source = dir.path().join("authority.pem");
    let firefox = home.join(".mozilla/firefox/abcd.default");
    std::fs::create_dir_all(&firefox).unwrap();
    certutil(&firefox, &["-N", "--empty-password"]).expect("a Firefox profile");
    let databases = [firefox, home.join(".local/share/pki/nssdb")];

    let first = authority(&source);
    assert!(install_to_nss(&source, &homes).unwrap().is_empty());
    for db in &databases {
        assert!(holds(db, &first), "{}", db.display());
    }

    // A new authority takes the place of the one of an earlier install.
    let second = authority(&source);
    assert!(install_to_nss(&source, &homes).unwrap().is_empty());
    for db in &databases {
        assert!(holds(db, &second), "{}", db.display());
        assert!(!holds(db, &first), "{}", db.display());
    }

    // A database certutil cannot open is named, and stops none of the others.
    let broken = firefox_profile(&home, ".mozilla/firefox", "broken.default");
    std::fs::write(broken.join("cert9.db"), "not a database").unwrap();
    let third = authority(&source);
    assert_eq!(install_to_nss(&source, &homes).unwrap(), [broken]);
    assert!(holds(&databases[1], &third));
}
