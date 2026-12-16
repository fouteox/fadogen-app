use super::*;

/// A member who lacks the signing key tries the admin-demotion DoS: open the
/// outer envelope, blank `admin_envelope` (locking every admin out of the
/// signing key), and re-seal with the original signature. The extended
/// signature now binds `admin_envelope`, so the tamper is rejected.
#[test]
fn blanking_admin_envelope_breaks_signature() {
    let admin_secret = crypto::test_helpers::generate_secret_key();
    let admin_pubkey = crypto::test_helpers::get_public_key(&admin_secret);
    let member_secret = crypto::test_helpers::generate_secret_key();
    let member_pubkey = crypto::test_helpers::get_public_key(&member_secret);

    let (sk, _) = crypto::generate_signing_keypair().unwrap();
    let (payload, members) = make_test_payload(&admin_pubkey, &member_pubkey);
    let (blob, anchor) = team_blob(&members, &payload, &sk, 1);

    // The untampered blob verifies for the member.
    assert!(decrypt_team_blob(&blob, &member_secret, &anchor).is_ok());

    let mut inner = open_inner(&blob, &member_secret);
    assert!(!inner.admin_envelope.is_empty());
    inner.admin_envelope = String::new();
    let tampered = reseal(&inner, &[&admin_pubkey, &member_pubkey]);

    assert!(matches!(
        decrypt_team_blob(&tampered, &member_secret, &anchor),
        Err(TeamError::SignatureInvalid(_))
    ));
}

/// The team signature binds `H(control_log)`, so a member cannot inject (or
/// drop) a control-plane op under a valid signature, even one that is itself
/// validly self-signed. This is the whole-set integrity that complements each
/// op's own per-author signature.
#[test]
fn tampering_control_log_breaks_signature() {
    use crate::domain::teams::control::op::{ControlOp, ControlOpKind};

    let admin_secret = crypto::test_helpers::generate_secret_key();
    let admin_pubkey = crypto::test_helpers::get_public_key(&admin_secret);
    let member_secret = crypto::test_helpers::generate_secret_key();
    let member_pubkey = crypto::test_helpers::get_public_key(&member_secret);

    let (sk, vk) = crypto::generate_signing_keypair().unwrap();
    let vk_b64 = crypto::verifying_key_to_base64(&vk);
    let (payload, members) = make_test_payload(&admin_pubkey, &member_pubkey);
    let control_log = control::test_support::control_log(&members, &vk_b64);
    let anchor = control::test_support::genesis_hash(&control_log);
    let blob = create_team_blob(&members, &snap(&payload), &auth(&sk, &control_log, 1)).unwrap();

    // The member forges a perfectly valid op signed by THEIR OWN identity and
    // splices it into the log. The op self-verifies, but the team signature no
    // longer covers the mutated log → the blob is rejected before authority is
    // ever derived from it.
    let (attacker_sk, _) = crypto::signing_keypair_from_seed(&[42u8; 32]);
    let forged_op = ControlOp::signed(
        ControlOpKind::AddMember {
            public_key: member_pubkey.clone(),
            signing_identity: crypto::verifying_key_to_base64(&attacker_sk.verifying_key()),
            role: TeamRole::Admin,
        },
        control::fold::heads(&control_log),
        &attacker_sk,
    );
    assert!(forged_op.verify(), "the spliced op is itself well-signed");

    let mut inner = open_inner(&blob, &member_secret);
    let before = inner.control_log.len();
    inner.control_log.push(forged_op);
    assert_eq!(inner.control_log.len(), before + 1, "the op was spliced in");
    let tampered = reseal(&inner, &[&admin_pubkey, &member_pubkey]);

    assert!(matches!(
        decrypt_team_blob(&tampered, &member_secret, &anchor),
        Err(TeamError::SignatureInvalid(_))
    ));
}
