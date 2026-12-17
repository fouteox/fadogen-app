use super::*;
use crate::domain::identity::service as identity_service;

#[test]
fn test_encrypt_decrypt_personal_blob_roundtrip() {
    let kp = identity_service::test_keypair();
    let payload = PersonalBlobPayload {
        version: 42,
        teams: vec![PersonalTeamEntry {
            team_id: "team-1".into(),
            topic_id: "abcdef".into(),
            trusted_genesis_hash: "genesis-123".into(),
        }],
        device_node_ids: vec!["node-a".into(), "node-b".into()],
        github_token: None,
    };

    let encrypted = encrypt_personal_blob(&payload, &kp.public_key).unwrap();
    let decrypted = decrypt_personal_blob(&encrypted, &kp.private_key).unwrap();

    assert_eq!(decrypted.version, 42);
    assert_eq!(decrypted.teams.len(), 1);
    assert_eq!(decrypted.teams[0].team_id, "team-1");
    assert_eq!(decrypted.device_node_ids.len(), 2);
    assert!(decrypted.github_token.is_none());
}

#[test]
fn test_decrypt_personal_blob_wrong_key_fails() {
    let kp1 = identity_service::test_keypair();
    let kp2 = identity_service::test_keypair();

    let payload = PersonalBlobPayload {
        version: 1,
        teams: vec![],
        device_node_ids: vec![],
        github_token: None,
    };

    let encrypted = encrypt_personal_blob(&payload, &kp1.public_key).unwrap();
    let result = decrypt_personal_blob(&encrypted, &kp2.private_key);
    assert!(result.is_err());
}

#[test]
fn test_personal_blob_serialization() {
    let payload = PersonalBlobPayload {
        version: 5,
        teams: vec![
            PersonalTeamEntry {
                team_id: "t1".into(),
                topic_id: "topic1".into(),
                trusted_genesis_hash: "genesis-1".into(),
            },
            PersonalTeamEntry {
                team_id: "t2".into(),
                topic_id: "topic2".into(),
                trusted_genesis_hash: "genesis-2".into(),
            },
        ],
        device_node_ids: vec!["dev1".into()],
        github_token: None,
    };

    let json = serde_json::to_string(&payload).unwrap();
    let parsed: PersonalBlobPayload = serde_json::from_str(&json).unwrap();

    assert_eq!(parsed.version, 5);
    assert_eq!(parsed.teams.len(), 2);
    assert_eq!(parsed.device_node_ids.len(), 1);
    assert!(parsed.github_token.is_none());
}

#[test]
fn test_encrypt_decrypt_personal_blob_with_github_token() {
    let kp = identity_service::test_keypair();
    let payload = PersonalBlobPayload {
        version: 10,
        teams: vec![],
        device_node_ids: vec!["node-a".into()],
        github_token: Some("ghp_test_token_123".into()),
    };

    let encrypted = encrypt_personal_blob(&payload, &kp.public_key).unwrap();
    let decrypted = decrypt_personal_blob(&encrypted, &kp.private_key).unwrap();

    assert_eq!(decrypted.version, 10);
    assert_eq!(
        decrypted.github_token.as_deref(),
        Some("ghp_test_token_123")
    );
}

#[test]
fn test_personal_blob_deserialize_without_optional_github_token() {
    // Verify serde handles a missing optional github_token field
    let json = r#"{"version":3,"teams":[],"deviceNodeIds":["d1"]}"#;
    let parsed: PersonalBlobPayload = serde_json::from_str(json).unwrap();

    assert_eq!(parsed.version, 3);
    assert!(parsed.github_token.is_none());
}

// =========================================================================
// compute_token_action tests
// =========================================================================

#[test]
fn test_token_action_remote_has_token_local_none() {
    let remote = Some("tok".to_string());
    assert_eq!(
        compute_token_action(None, &remote),
        TokenAction::Store("tok".to_string())
    );
}

#[test]
fn test_token_action_remote_none_local_has_token() {
    assert_eq!(
        compute_token_action(Some("tok"), &None),
        TokenAction::Delete
    );
}

#[test]
fn test_token_action_both_same() {
    let remote = Some("tok".to_string());
    assert_eq!(
        compute_token_action(Some("tok"), &remote),
        TokenAction::NoOp
    );
}

#[test]
fn test_token_action_both_different() {
    let remote = Some("new".to_string());
    assert_eq!(
        compute_token_action(Some("old"), &remote),
        TokenAction::Store("new".to_string())
    );
}

#[test]
fn test_token_action_both_none() {
    assert_eq!(compute_token_action(None, &None), TokenAction::NoOp);
}
