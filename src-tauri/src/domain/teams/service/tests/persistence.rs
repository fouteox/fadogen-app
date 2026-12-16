use super::*;

/// End-to-end through the service + DB: removing a member advances the
/// generation (exposing the token and the provisioned server); acknowledge
/// refuses while the server is still exposed; once the server is rotated,
/// acknowledge settles the token. Covers the `remove_member` →
/// `record_member_removal` wiring and `acknowledge_credential_rotation`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removal_exposes_credentials_then_acknowledge_settles_tokens() {
    let (_dir, pool, team_id, secret) = team_on_disk().await;

    let svc = TeamService::with_key(pool.clone(), secret);

    // Inject a token + a provisioned server, both born at the current gen (0).
    svc.mutate_as_admin(&team_id, |p, _| {
        p.integrations.push(integration("int-1", 0));
        p.servers.push(server("srv-1", true, 0));
        Ok(())
    })
    .await
    .expect("inject integration and server");

    // A second member to remove (can't remove self / the last admin).
    let member_secret = crypto::test_helpers::generate_secret_key();
    let member_pk = derive_public_key(&member_secret).expect("derive member key");
    svc.add_member(&team_id, &member_pk, "", "member", TeamRole::Member)
        .await
        .expect("add member");

    svc.remove_member(&team_id, &member_pk)
        .await
        .expect("remove member");
    let after = svc.get_team_payload(&team_id).await.unwrap().payload;
    let generation = after.rotation_generation;
    assert_eq!(generation, 1, "the removal advanced the generation");
    assert!(
        after.integrations[0].is_exposed(generation),
        "token exposed"
    );
    assert!(
        after.servers[0].is_exposed(generation),
        "provisioned server exposed"
    );

    // Acknowledge refuses while the server SSH rotation is still unsettled.
    assert!(
        svc.acknowledge_credential_rotation(&team_id).await.is_err(),
        "acknowledge must refuse while a server is still exposed"
    );

    // Simulate the SSH rotation completing for the server.
    svc.mutate_as_admin(&team_id, |p, _| {
        p.servers[0].rotated_generation = p.rotation_generation;
        Ok(())
    })
    .await
    .expect("settle server rotation");

    // Now acknowledge settles the token to the current generation.
    svc.acknowledge_credential_rotation(&team_id)
        .await
        .expect("acknowledge");
    let after_ack = svc.get_team_payload(&team_id).await.unwrap().payload;
    let generation = after_ack.rotation_generation;
    assert!(
        !after_ack.integrations[0].is_exposed(generation),
        "token settled by acknowledge"
    );
    assert!(
        !after_ack.servers[0].is_exposed(generation),
        "server settled"
    );

    pool.close().await;
}

/// D3 wiring: once the carried-forward history outgrows the threshold,
/// `build_and_persist_blob` compacts the snapshot before signing. The stored
/// blob becomes shallow yet still decrypts to the exact current view and
/// generation, proving a compacted snapshot signs and round-trips losslessly
/// through the envelope on the real service seam.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oversized_history_is_compacted_on_persist() {
    let (_dir, pool, team_id, secret) = team_on_disk().await;

    let svc = TeamService::with_key(pool.clone(), secret);

    // Grow a tall history cheaply (CRDT only, no per-step crypto), well past the
    // compaction threshold so the next persist must compact.
    let decrypted = svc.get_team_payload(&team_id).await.unwrap();
    let mut base = decrypted.snapshot.clone();
    for i in 0..540 {
        let mut p = crdt::hydrate(&base).unwrap();
        p.description = Some(format!("v{i}"));
        base = crdt::apply_onto(&base, &p).unwrap();
    }
    assert!(
        !crdt::is_shallow(&base).unwrap() && crdt::history_len(&base).unwrap() > 512,
        "the grown history is full and past the threshold"
    );

    // Persist through the real service seam (apply_onto + compact_if_oversized).
    let payload = crdt::hydrate(&base).unwrap();
    let material = TeamService::resolve_signing_material(&decrypted, false).unwrap();
    svc.build_and_persist_blob(
        &team_id,
        &payload,
        &base,
        &crate::domain::teams::envelope::BlobAuthority {
            signing_key: &material.signing_key,
            control_log: &decrypted.control_log,
            version: decrypted.version + 1,
        },
        crate::domain::teams::service::SizePolicy::Unrefusable,
    )
    .await
    .expect("persist oversized blob");

    // The stored blob is now shallow, yet decrypts to the exact current view.
    let after = svc.get_team_payload(&team_id).await.unwrap();
    assert!(
        crdt::is_shallow(&after.snapshot).unwrap(),
        "persisting an oversized history compacts the stored blob"
    );
    assert_eq!(after.payload.description.as_deref(), Some("v539"));
    assert_eq!(after.payload.name, "t");

    pool.close().await;
}
