use crate::domain::{
    blob::{recovery, service as backup},
    github::service as token,
    identity::service as id,
    teams::{
        service::TeamService,
        sync::peers::{PeerRepository, PersonalPeerRepository},
    },
};
use crate::infra::keychain;
use std::{env, fs, process::Command};

const PEER: &str = "5866666666666666666666666666666666666666666666666666666666666666";
const MARKER: &str = "synthetic-local-only-674";

#[test]
fn roundtrip() {
    assert_eq!(env::var("QA_HOST").as_deref(), Ok("github-hosted"));
    assert_eq!(
        env::var("GITHUB_REF").as_deref(),
        Ok("refs/heads/codex/recette-metier-674")
    );
    let tmp = tempfile::tempdir().unwrap();
    for phase in [
        "export",
        "clear",
        "reject",
        "interrupt",
        "resume",
        "check",
        "clean",
        "empty",
    ] {
        let status = Command::new(env::current_exe().unwrap())
            .args(["--exact", "native_recovery::phase", "--nocapture"])
            .env("QA_PHASE", phase)
            .current_dir(tmp.path())
            .status()
            .unwrap();
        assert_eq!(
            status.code(),
            Some(if phase == "interrupt" { 86 } else { 0 }),
            "{phase}"
        );
        println!("QA native keyring {phase} OK");
    }
}

#[tokio::test]
async fn phase() {
    assert_eq!(env::var("QA_HOST").as_deref(), Ok("github-hosted"));
    assert_eq!(
        env::var("GITHUB_REF").as_deref(),
        Ok("refs/heads/codex/recette-metier-674")
    );
    let stage = env::var("QA_PHASE").unwrap();
    crate::paths::init_test_identifier();
    keychain::init().unwrap();
    let db = sqlx::sqlite::SqlitePoolOptions::new()
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(if stage == "export" {
                    "source.db"
                } else {
                    "destination.db"
                })
                .create_if_missing(true)
                .foreign_keys(true)
                .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal),
        )
        .await
        .unwrap();
    sqlx::migrate!().run(&db).await.unwrap();
    let file = "équipe QA.fadogen";
    let key = || {
        id::derive_keypair_from_mnemonic(&fs::read_to_string("phrase").unwrap())
            .unwrap()
            .private_key
    };
    let pending = || {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM recovery_journal WHERE committed=1")
            .fetch_one(&db)
    };
    match stage.as_str() {
        "export" => {
            assert!(!id::has_private_key().unwrap() && !token::has_token().await.unwrap());
            let person = id::generate_identity().unwrap();
            id::save_private_key_async(&person.private_key)
                .await
                .unwrap();
            backup::create_user_blob(&person.public_key, &db)
                .await
                .unwrap();
            let teams = TeamService::with_key(db.clone(), person.private_key.clone());
            let (team, _) = teams
                .create_team("Équipe de recette", Some("Isolated"), Some("Ada"))
                .await
                .unwrap();
            PeerRepository::new(db.clone())
                .upsert_peer(&team.id, PEER)
                .await
                .unwrap();
            PersonalPeerRepository::new(db.clone())
                .upsert(PEER)
                .await
                .unwrap();
            token::store_token(MARKER).await.unwrap();
            let data = backup::prepare_export_blob(&db).await.unwrap();
            for value in [
                MARKER,
                &person.mnemonic,
                &person.private_key,
                "Équipe de recette",
                PEER,
            ] {
                assert!(!data.contains(value));
            }
            fs::write(file, data).unwrap();
            fs::write("phrase", person.mnemonic).unwrap();
            fs::write("team", team.id).unwrap();
        }
        "clear" | "clean" => {
            assert!(id::require_private_key().unwrap() == key());
            assert!(token::get_token().await.unwrap().as_deref() == Some(MARKER));
            keychain::delete_credential_async(id::AGE_PRIVATE_KEY)
                .await
                .unwrap();
            token::delete_token().await.unwrap();
        }
        "reject" => {
            assert!(!id::has_private_key().unwrap() && !token::has_token().await.unwrap());
            let wrong = id::generate_identity().unwrap();
            assert!(
                backup::import_user_blob_from_file(file, &wrong.private_key, &db)
                    .await
                    .is_err()
            );
            let data = fs::read(file).unwrap();
            fs::write("cut", &data[..data.len() / 2]).unwrap();
            assert!(
                backup::import_user_blob_from_file("cut", &key(), &db)
                    .await
                    .is_err()
            );
            sqlx::query("CREATE TRIGGER refused BEFORE INSERT ON team_peers BEGIN SELECT RAISE(ABORT,'refused'); END").execute(&db).await.unwrap();
            assert!(
                backup::import_user_blob_from_file(file, &key(), &db)
                    .await
                    .is_err()
            );
            sqlx::query("DROP TRIGGER refused")
                .execute(&db)
                .await
                .unwrap();
            assert!(!backup::has_user_blob(&db).await.unwrap() && !id::has_private_key().unwrap());
            assert!(!keychain::has_credential("recovery_candidate").unwrap());
            for sql in [
                "SELECT count(*) FROM teams",
                "SELECT count(*) FROM team_peers",
                "SELECT count(*) FROM personal_peers",
                "SELECT count(*) FROM recovery_journal",
            ] {
                assert_eq!(
                    sqlx::query_scalar::<_, i64>(sql)
                        .fetch_one(&db)
                        .await
                        .unwrap(),
                    0
                );
            }
        }
        "interrupt" => {
            sqlx::query("CREATE TRIGGER fail_finish BEFORE DELETE ON recovery_journal WHEN OLD.committed=1 BEGIN SELECT RAISE(ABORT,'finish failed'); END").execute(&db).await.unwrap();
            assert!(
                backup::import_user_blob_from_file(file, &key(), &db)
                    .await
                    .is_err()
            );
            assert_eq!(pending().await.unwrap(), 1);
            assert!(id::require_private_key().unwrap() == key());
            std::process::exit(86)
        }
        "resume" | "check" => {
            if stage == "resume" {
                assert_eq!(pending().await.unwrap(), 1);
                sqlx::query("DROP TRIGGER fail_finish")
                    .execute(&db)
                    .await
                    .unwrap();
            }
            recovery::resume(&db).await.unwrap();
            assert_eq!(pending().await.unwrap(), 0);
            assert!(id::require_private_key().unwrap() == key());
            assert!(!keychain::has_credential("recovery_candidate").unwrap());
            assert!(token::get_token().await.unwrap().as_deref() == Some(MARKER));
            let blob = backup::get_user_blob(&db).await.unwrap();
            let team = fs::read_to_string("team").unwrap();
            assert_eq!(blob.current_team_id.as_ref(), Some(&team));
            let teams = TeamService::with_key(db.clone(), key());
            assert_eq!(
                teams.get_team(&team).await.unwrap().name,
                "Équipe de recette"
            );
            let peers = PeerRepository::new(db.clone())
                .get_peers(&team)
                .await
                .unwrap();
            assert_eq!(peers.len(), 1);
            assert_eq!(peers[0].node_id, PEER);
            assert_eq!(
                PersonalPeerRepository::new(db.clone())
                    .node_ids()
                    .await
                    .unwrap(),
                vec![PEER.to_string()]
            );
            let row:(i64,String,i64)=sqlx::query_as("SELECT onboarding_completed,current_team_id,personal_blob_version FROM settings WHERE id=1").fetch_one(&db).await.unwrap();
            assert_eq!(row, (1, team, blob.personal_blob_version as i64 + 1));
            assert_eq!(
                sqlx::query_scalar::<_, String>("PRAGMA integrity_check")
                    .fetch_one(&db)
                    .await
                    .unwrap(),
                "ok"
            );
            assert!(
                sqlx::query("PRAGMA foreign_key_check")
                    .fetch_all(&db)
                    .await
                    .unwrap()
                    .is_empty()
            );
            assert!(
                !backup::prepare_export_blob(&db)
                    .await
                    .unwrap()
                    .contains(MARKER)
            );
        }
        "empty" => assert!(!id::has_private_key().unwrap() && !token::has_token().await.unwrap()),
        _ => panic!("unknown phase"),
    }
    db.close().await;
    println!("QA finished {stage}");
}
