use std::collections::HashMap;

use serde_json::json;

use super::test_support::Publisher;
use super::*;

type Versions = HashMap<String, String>;

const FILE: &str = "metadata-composer.json";

/// Reads `document` as the catalogue of Composer.
fn open(catalogues: &Catalogues, document: &[u8]) -> Result<Versions> {
    catalogues.open(FILE, &serde_json::from_slice(document).unwrap())
}

fn refusal(result: Result<Versions>) -> String {
    result.expect_err("refused").to_string()
}

#[test]
fn a_catalogue_is_read_from_its_sealed_document() {
    let root = tempfile::tempdir().unwrap();
    let publisher = Publisher::default();
    let catalogues = publisher.catalogues("", root.path());

    let document = publisher.seal("composer", 10, &json!({ "latest": "2.10.3" }));

    assert_eq!(open(&catalogues, &document).unwrap()["latest"], "2.10.3");
}

#[test]
fn a_document_signed_by_ssh_keygen_is_read() {
    let root = tempfile::tempdir().unwrap();
    let catalogues = Catalogues {
        base_url: String::new(),
        signers: signers(include_str!("fixtures/signers")).unwrap(),
        accepted: root.path().into(),
    };

    let read = open(&catalogues, include_bytes!("fixtures/composer.json"));

    assert_eq!(read.unwrap()["latest"], "2.10.3");
}

#[test]
fn a_content_changed_after_its_signature_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let publisher = Publisher::default();
    let catalogues = publisher.catalogues("", root.path());
    let document = publisher.seal("composer", 10, &json!({ "latest": "2.10.3" }));
    let changed = String::from_utf8(document)
        .unwrap()
        .replace("2.10.3", "6.6.6");

    let refusal = refusal(open(&catalogues, changed.as_bytes()));

    assert!(refusal.contains("not signed by Fadogen"), "{refusal}");
}

#[test]
fn the_signature_of_another_key_or_for_another_use_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let publisher = Publisher::default();
    let catalogues = publisher.catalogues("", root.path());
    let content = json!({ "name": FILE, "issued": 10, "catalogue": {} }).to_string();
    assert!(open(&catalogues, &publisher.sign(SCOPE, &content)).is_ok());

    for document in [
        Publisher::default().sign(SCOPE, &content),
        publisher.sign("git", &content),
    ] {
        let refusal = refusal(open(&catalogues, &document));
        assert!(refusal.contains("not signed by Fadogen"), "{refusal}");
    }
}

#[test]
fn a_catalogue_does_not_stand_for_another() {
    let root = tempfile::tempdir().unwrap();
    let publisher = Publisher::default();
    let catalogues = publisher.catalogues("", root.path());

    let refusal = refusal(open(&catalogues, &publisher.seal("reverb", 10, &json!({}))));

    assert!(
        refusal.contains("it holds metadata-reverb.json"),
        "{refusal}"
    );
}

#[test]
fn a_catalogue_older_than_the_last_one_read_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let publisher = Publisher::default();
    let dated = |issued| publisher.seal("composer", issued, &json!({}));
    let read = |issued| open(&publisher.catalogues("", root.path()), &dated(issued));
    read(10).unwrap();
    read(20).unwrap();
    read(20).expect("the same one is read again");

    let refusal = refusal(read(10));

    assert!(refusal.contains("before the one of 20"), "{refusal}");
    read(20).expect("a refusal changes nothing");
}

#[test]
fn a_refused_catalogue_does_not_date_the_last_one_read() {
    let root = tempfile::tempdir().unwrap();
    let publisher = Publisher::default();
    let catalogues = publisher.catalogues("", root.path());
    let forged = Publisher::default().seal("composer", 99, &json!({}));
    open(&catalogues, &forged).expect_err("refused");

    assert!(open(&catalogues, &publisher.seal("composer", 10, &json!({}))).is_ok());
}

#[test]
fn a_date_left_unreadable_holds_nothing_back() {
    let root = tempfile::tempdir().unwrap();
    let publisher = Publisher::default();
    let catalogues = publisher.catalogues("", root.path());
    std::fs::create_dir_all(&catalogues.accepted).unwrap();
    std::fs::write(catalogues.accepted.join(FILE), b"").unwrap();

    assert!(open(&catalogues, &publisher.seal("composer", 10, &json!({}))).is_ok());
}

#[test]
fn the_app_ships_the_keys_it_accepts() {
    let shipped = signers(SIGNERS).unwrap();
    assert!(!shipped.is_empty());
    assert!(shipped.iter().all(|key| key.algorithm().is_ed25519()));
}
