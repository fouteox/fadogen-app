use super::*;

fn postgres_into_the_container(dir: &Path) -> DataCopy<'_> {
    DataCopy {
        member: postgres_member(),
        ..into_the_container(dir)
    }
}

#[tokio::test]
async fn the_extension_probe_asks_the_native_catalog_what_only_a_superuser_creates() {
    // The load runs under the owner role, which cannot create an
    // extension reserved to a superuser (#169). The source's own catalog
    // says which ones it carries, so the copy asks it before touching
    // the target, and never reads what a client printed (issue #309).
    let dir = tempfile::tempdir().unwrap();
    let copy = postgres_into_the_container(dir.path());
    let probe = String::from_utf8(postgres_extensions_probe(&copy).unwrap().render()).unwrap();
    let clients = FakeClients::new();
    let output = clients.run(&probe).await;
    assert!(output.status.success(), "{output:?}");
    let calls = clients.calls();
    let catalog = named(calls.clone(), "psql");
    assert_eq!(catalog.len(), 2, "{calls:?}");
    assert!(
        catalog[0].ends_with("-d postgres -h host.containers.internal -p 5432 -U root"),
        "the maintenance database says whether the project's own exists: {catalog:?}"
    );
    let client = &catalog[1];
    assert!(
        client.ends_with("-h host.containers.internal -p 5432 -U root"),
        "the source is the native instance, joined as the copy joins it: {client}"
    );
    assert!(
        client.starts_with("PGDATABASE=app psql"),
        "in the project's own database, and as the native superuser, not the owner: {client}"
    );
    assert!(
        client.contains(" -q -At "),
        "one bare name per line, no command tag: {client}"
    );
    assert!(client.contains("ON_ERROR_STOP=1"));
    let ready = named(calls, "pg_isready");
    assert!(
        !ready.is_empty()
            && ready
                .iter()
                .all(|call| call.contains("-h host.containers.internal")),
        "only the source is waited for: {ready:?}"
    );

    // What the client is handed, read back from its standard output.
    let handed = String::from_utf8(output.stdout).unwrap();
    assert!(
        handed.starts_with(POSTGRES_SQL_PREAMBLE),
        "the search path is pinned first: {handed}"
    );
    assert!(
        handed.contains(
            "FROM pg_extension e LEFT JOIN pg_available_extension_versions v ON v.name = \
                 e.extname AND v.version = e.extversion WHERE v.name IS NULL OR (v.superuser \
                 AND NOT v.trusted)"
        ),
        "an extension that needs no superuser, trusted or not, is left alone, and one \
             with no metadata is kept: {handed}"
    );
    assert!(
        handed.contains(
            "SELECT CASE WHEN v.name IS NOT NULL AND e.extname ~ '^[A-Za-z0-9_-]+$' THEN \
                 e.extname ELSE '?' END"
        ),
        "a name that cannot be shown prints a mark, never a blank line: {handed}"
    );
}

#[tokio::test]
async fn a_database_name_cannot_break_out_of_the_extension_probe() {
    let dir = tempfile::tempdir().unwrap();
    let witness = dir.path().join("broke-out");
    let hostile = format!("x'; touch {}; #", witness.display());
    let mut member = postgres_member();
    member.database = &hostile;
    let copy = DataCopy {
        member,
        ..into_the_container(dir.path())
    };
    let probe = String::from_utf8(postgres_extensions_probe(&copy).unwrap().render()).unwrap();
    let clients = FakeClients::new();
    let output = clients.run(&probe).await;
    assert!(output.status.success(), "{output:?}");
    assert!(!witness.exists(), "the name ran instead of being a value");
    let calls = clients.calls();
    assert!(
        calls
            .iter()
            .any(|call| call.starts_with(&format!("PGDATABASE={hostile} psql "))),
        "the name reaches the client intact: {calls:?}"
    );
}

#[tokio::test]
async fn a_source_carrying_a_superuser_extension_is_refused_before_any_backup() {
    // The load under the owner role would fail on it anyway: the copy
    // is refused while the target is still intact, and the developer is
    // told which extensions to drop (issue #309).
    let dir = tempfile::tempdir().unwrap();
    let podman = member_running().ssh_output(output(0, "adminpack\npg_stat_statements\n"));
    let (emitter, events) = recording_emitter();

    let failure = copy_database(&podman, &postgres_into_the_container(dir.path()), &emitter)
        .await
        .expect_err("the copy is refused");

    let ServiceError::UntrustedPostgresExtensions { name, extensions } = &failure else {
        panic!("{failure}");
    };
    assert_eq!(name, "app");
    assert_eq!(extensions, &["adminpack", "pg_stat_statements"]);
    // The read of the member, then the probe, and nothing else.
    let calls = podman.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(script(&calls[1]).contains("pg_available_extension_versions"));
    assert!(
        std::fs::read_dir(dir.path()).is_ok_and(|mut entries| entries.next().is_none()),
        "no backup was taken"
    );
    assert!(events.lock().unwrap().is_empty(), "no phase was announced");
}

#[tokio::test]
async fn a_source_with_no_superuser_extension_copies_as_before() {
    let dir = tempfile::tempdir().unwrap();
    let podman = member_running()
        .ssh_output(output(0, ""))
        .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
        .ssh_output(output(0, ""));

    copy_database(
        &podman,
        &postgres_into_the_container(dir.path()),
        &silent_emitter(),
    )
    .await
    .expect("the copy succeeds");

    let calls = &podman.calls()[1..];
    assert_eq!(calls.len(), 3, "probe, save, load");
    assert!(script(&calls[0]).contains("pg_available_extension_versions"));
    assert!(script(&calls[1]).contains("pg_dump"));
    assert!(script(&calls[2]).contains("--single-transaction"));
}

#[tokio::test]
async fn a_probe_that_cannot_run_refuses_the_copy_before_any_backup() {
    // A source out of reach is no source without the database: the probe
    // fails, and what it printed stays out of the error.
    let dir = tempfile::tempdir().unwrap();
    let podman = member_running().ssh_output(CommandOutput {
        code: Some(2),
        stdout: String::new(),
        stderr: "FATAL:  the database system is shutting down".into(),
    });

    let failure = copy_database(
        &podman,
        &postgres_into_the_container(dir.path()),
        &silent_emitter(),
    )
    .await
    .expect_err("the copy is refused");

    let ServiceError::DataCopyFailed { name, detail } = &failure else {
        panic!("{failure}");
    };
    assert_eq!(name, "app");
    assert_eq!(
        detail,
        "the extensions of the native database could not be read, the target was left untouched"
    );
    assert_eq!(podman.calls().len(), 2);
    assert!(
        std::fs::read_dir(dir.path()).is_ok_and(|mut entries| entries.next().is_none()),
        "no backup was taken"
    );
}

#[tokio::test]
async fn the_way_back_to_native_probes_nothing() {
    // The way back loads as the native superuser, which creates any
    // extension the member carries.
    let dir = tempfile::tempdir().unwrap();
    let podman = member_running()
        .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
        .ssh_output(output(0, ""));
    let copy = DataCopy {
        direction: CopyDirection::ToNative,
        member_start_timeout: None,
        ..postgres_into_the_container(dir.path())
    };

    copy_database(&podman, &copy, &silent_emitter())
        .await
        .expect("the copy succeeds");

    let calls = &podman.calls()[1..];
    assert_eq!(calls.len(), 2, "save, load");
    for call in calls {
        assert!(!script(call).contains("pg_available_extension_versions"));
    }
}

#[test]
fn only_a_plausible_extension_name_is_named_from_the_probe() {
    assert_eq!(superuser_extensions(""), Some(vec![]));
    assert_eq!(
        superuser_extensions("pg_stat_statements\n"),
        Some(vec!["pg_stat_statements".to_string()])
    );
    assert_eq!(
        superuser_extensions("adminpack\npg_stat_statements\nuuid-ossp\n"),
        Some(
            ["adminpack", "pg_stat_statements", "uuid-ossp"]
                .map(String::from)
                .to_vec()
        )
    );
    // A line of another shape never reaches the error, and it is not
    // read as no extension either: a custom extension may be named
    // `acme.audit`, and the load would be refused it all the same.
    assert_eq!(superuser_extensions("acme.audit\n"), None);
    assert_eq!(superuser_extensions("hstore\nx';\n"), None);
    // The mark the query prints for an extension it does not name, and
    // a blank line, which the query never prints for a row, both refuse.
    assert_eq!(superuser_extensions("?\n"), None);
    assert_eq!(superuser_extensions("hstore\n?\n"), None);
    assert_eq!(superuser_extensions("\n"), None);
    assert_eq!(superuser_extensions("hstore\n \n"), None);
}

#[tokio::test]
async fn a_probe_naming_an_extension_it_cannot_show_still_refuses_the_copy() {
    for printed in ["acme.audit\n", "?\n"] {
        let dir = tempfile::tempdir().unwrap();
        let podman = member_running().ssh_output(output(0, printed));

        let failure = copy_database(
            &podman,
            &postgres_into_the_container(dir.path()),
            &silent_emitter(),
        )
        .await
        .expect_err("the copy is refused");

        let ServiceError::DataCopyFailed { name, detail } = &failure else {
            panic!("{failure}");
        };
        assert_eq!(name, "app");
        assert!(!detail.contains("acme"), "{detail}");
        assert!(detail.contains("cannot bring into the pod"), "{detail}");
        assert_eq!(podman.calls().len(), 2, "no phase followed the probe");
        assert!(
            std::fs::read_dir(dir.path()).is_ok_and(|mut entries| entries.next().is_none()),
            "no backup was taken"
        );
    }
}
