use super::*;

#[test]
fn a_port_a_connection_url_carries_is_written_back_into_that_url() {
    // A Symfony project has no split keys: Doctrine reads DATABASE_URL
    // alone, so the port moves inside it and every other component the
    // recipe wrote stands.
    let derived = env_services::derive_services(
        "DATABASE_URL=\"mysql://root@127.0.0.1:3306/app?serverVersion=12.3.3-MariaDB&charset=utf8mb4\"\n",
        Dialect::Symfony,
    );
    let installed = [service(ServiceType::MySQL, "9", 3306)];
    let plan = build_plan(&NativePlanInputs {
        installed: &installed,
        ..inputs(&derived, &macos_metadata())
    });
    assert_eq!(
        plan.installs,
        vec![NativeInstall {
            service_type: ServiceType::MariaDB,
            major: "12".to_string(),
            port: 3307,
        }]
    );
    assert_eq!(
        plan.env_writes,
        vec![EnvWrite {
            key: "DATABASE_URL".to_string(),
            value: "mysql://root@127.0.0.1:3307/app?serverVersion=12.3.3-MariaDB&charset=utf8mb4"
                .to_string(),
            port: 3307,
        }]
    );
}

#[tokio::test]
async fn applying_the_writes_moves_the_keys_the_env_already_has() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(
        dir.path().join(".env"),
        "APP_NAME=Laravel\nDB_CONNECTION=mariadb\nDB_PORT=3306\n# DB_SOCKET=\n",
    )
    .expect("write .env");
    apply_env_writes(
        dir.path(),
        &[EnvWrite {
            key: "DB_PORT".to_string(),
            value: "3307".to_string(),
            port: 3307,
        }],
    )
    .await
    .expect("apply");
    assert_eq!(
        std::fs::read_to_string(dir.path().join(".env")).expect("read"),
        "APP_NAME=Laravel\nDB_CONNECTION=mariadb\nDB_PORT=3307\n# DB_SOCKET=\n"
    );
}

#[tokio::test]
async fn applying_the_writes_keeps_the_quoting_and_creates_no_key() {
    // The doctrine-bundle recipe quotes DATABASE_URL: a plan that moves
    // its port writes it back the way the project spells it, and never
    // adds a key the project does not have.
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(
        dir.path().join(".env"),
        "APP_ENV=dev\nDATABASE_URL=\"mysql://root@127.0.0.1:3306/app?charset=utf8mb4\"\n",
    )
    .expect("write .env");
    apply_env_writes(
        dir.path(),
        &[
            EnvWrite {
                key: "DATABASE_URL".to_string(),
                value: "mysql://root@127.0.0.1:3307/app?charset=utf8mb4".to_string(),
                port: 3307,
            },
            EnvWrite {
                key: "REDIS_PORT".to_string(),
                value: "6380".to_string(),
                port: 6380,
            },
        ],
    )
    .await
    .expect("apply");
    assert_eq!(
        std::fs::read_to_string(dir.path().join(".env")).expect("read"),
        "APP_ENV=dev\nDATABASE_URL=\"mysql://root@127.0.0.1:3307/app?charset=utf8mb4\"\n"
    );
}

#[test]
fn an_env_port_another_major_holds_installs_beside_it_and_moves_the_env() {
    // MariaDB 10 is the project's native instance, so its member runs
    // 10, but this platform stopped serving 10, so the project comes
    // back on 11, which cannot take the port 10 already holds.
    let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
    let installed = [service(ServiceType::MariaDB, "10", 3306)];
    let plan = build_plan(&NativePlanInputs {
        installed: &installed,
        ..inputs(&derived, &metadata(&[("mariadb", &["11"])]))
    });
    assert_eq!(
        plan.installs,
        vec![NativeInstall {
            service_type: ServiceType::MariaDB,
            major: "11".to_string(),
            port: 3307,
        }]
    );
    assert_eq!(
        plan.env_writes,
        vec![EnvWrite {
            key: "DB_PORT".to_string(),
            value: "3307".to_string(),
            port: 3307,
        }]
    );
}

#[test]
fn a_port_only_a_messenger_dsn_names_is_moved_by_hand() {
    // Rebuilding that DSN would drop the stream name and the transport
    // options the derivation never reads, so the plan says so instead
    // of writing a value it cannot spell.
    let derived = env_services::derive_services(
        "MESSENGER_TRANSPORT_DSN=redis://127.0.0.1:6379/messages\n",
        Dialect::Symfony,
    );
    let installed = [service(ServiceType::Redis, "8", 6380)];
    let plan = build_plan(&NativePlanInputs {
        installed: &installed,
        ..inputs(&derived, &macos_metadata())
    });
    assert_eq!(plan.installs, vec![]);
    assert_eq!(plan.env_writes, vec![]);
    assert_eq!(
        plan.warnings,
        vec![
            // A Symfony project names its own cache keys, so none of
            // them crosses either way.
            NativePlanWarning::CachePrefixesUnknown,
            NativePlanWarning::PortNotWritable {
                service: ServiceType::Redis,
                port: 6380,
            },
        ]
    );
}

#[test]
fn two_new_members_never_claim_the_same_port() {
    let derived =
        laravel("DB_CONNECTION=mariadb\nDB_PORT=6379\nCACHE_STORE=redis\nREDIS_PORT=6379\n");
    let plan = build_plan(&inputs(&derived, &macos_metadata()));
    let ports: Vec<_> = plan.installs.iter().map(|install| install.port).collect();
    assert_eq!(ports, [6379, 6380]);
    assert_eq!(
        plan.env_writes,
        [EnvWrite {
            key: "REDIS_PORT".into(),
            value: "6380".into(),
            port: 6380
        }]
    );
}
