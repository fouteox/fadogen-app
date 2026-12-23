use super::*;

#[test]
fn a_member_major_no_instance_runs_is_installed_on_the_env_port() {
    // The native side is never assumed installed (ADR 0025): a project
    // that only ever ran in its pod comes back to an engine that has to
    // be downloaded first, and the `.env` port is free, so it stays.
    let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
    let plan = build_plan(&inputs(&derived, &macos_metadata()));
    assert_eq!(
        plan.installs,
        vec![NativeInstall {
            service_type: ServiceType::MariaDB,
            major: "12".to_string(),
            port: 3306,
        }]
    );
}

#[test]
fn an_instance_of_the_member_major_on_the_env_port_asks_for_nothing() {
    // The project's native instance IS the installed service of its
    // engine listening on its `.env` port: the member carries that
    // major, so coming back needs nothing.
    let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
    let installed = [service(ServiceType::MariaDB, "11", 3306)];
    let plan = build_plan(&NativePlanInputs {
        installed: &installed,
        ..inputs(&derived, &macos_metadata())
    });
    assert_eq!(plan.installs, vec![]);
}

#[test]
fn an_instance_of_the_member_major_listening_elsewhere_moves_the_env() {
    // MariaDB 12 runs, but on the port another engine already took:
    // the project comes back to that instance, and its `.env` follows.
    let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
    let installed = [service(ServiceType::MariaDB, "12", 3307)];
    let plan = build_plan(&NativePlanInputs {
        installed: &installed,
        ..inputs(&derived, &macos_metadata())
    });
    assert_eq!(plan.installs, vec![]);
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
fn an_env_port_another_engine_holds_installs_beside_it_and_moves_the_env() {
    // MySQL and MariaDB both default to 3306: the project comes back to
    // a MariaDB installed on the next free port, and its `.env` follows.
    let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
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
            key: "DB_PORT".to_string(),
            value: "3307".to_string(),
            port: 3307,
        }]
    );
}

#[test]
fn the_database_member_comes_back_on_the_major_its_deposit_records() {
    // The deposited member is what actually holds the data, and the
    // copy only crosses between the same version (ADR 0025): a project
    // whose member runs MariaDB 10 comes back on MariaDB 10, even where
    // a MariaDB 12 already listens on its `.env` port.
    let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
    let installed = [service(ServiceType::MariaDB, "12", 3306)];
    let plan = build_plan(&NativePlanInputs {
        installed: &installed,
        deposited_database: Some((DatabaseEngine::MariaDb, "10".to_string())),
        ..inputs(&derived, &macos_metadata())
    });
    assert_eq!(
        plan.installs,
        vec![NativeInstall {
            service_type: ServiceType::MariaDB,
            major: "10".to_string(),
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
    assert_eq!(plan.warnings, vec![]);
}

#[test]
fn a_database_member_on_a_major_the_platform_dropped_leaves_its_data_behind() {
    // The platform serves no binary for the major the member runs: the
    // project comes back on the highest one served, the rule of same
    // version no longer holds, and the plan says the data stays in the
    // pod, the same sentence a cache gets.
    let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
    let plan = build_plan(&NativePlanInputs {
        deposited_database: Some((DatabaseEngine::MariaDb, "9".to_string())),
        ..inputs(&derived, &macos_metadata())
    });
    assert_eq!(
        plan.warnings,
        vec![NativePlanWarning::MemberMajorUnavailable {
            service: ServiceType::MariaDB,
            major: "9".to_string(),
            fallback: Some("12".to_string()),
        }]
    );
    assert_eq!(
        plan.installs,
        vec![NativeInstall {
            service_type: ServiceType::MariaDB,
            major: "12".to_string(),
            port: 3306,
        }]
    );
}

#[test]
fn a_member_major_the_platform_does_not_serve_falls_back_to_the_highest() {
    // The catalog pins an image for a major this platform has no binary
    // for: the project comes back on the highest one it does serve, and
    // the rule of same version no longer holds, so its data stays in
    // the pod.
    let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
    let plan = build_plan(&inputs(&derived, &metadata(&[("mariadb", &["10", "11"])])));
    assert_eq!(
        plan.installs,
        vec![NativeInstall {
            service_type: ServiceType::MariaDB,
            major: "11".to_string(),
            port: 3306,
        }]
    );
    assert_eq!(
        plan.warnings,
        vec![NativePlanWarning::MemberMajorUnavailable {
            service: ServiceType::MariaDB,
            major: "12".to_string(),
            fallback: Some("11".to_string()),
        }]
    );
}

#[test]
fn an_engine_the_platform_serves_nothing_for_installs_nothing() {
    // Nothing can be invented: the plan says so and installs nothing.
    let derived = laravel("DB_CONNECTION=pgsql\nDB_PORT=5432\n");
    let plan = build_plan(&inputs(&derived, &metadata(&[("mariadb", &["12"])])));
    assert_eq!(plan.installs, vec![]);
    assert_eq!(
        plan.warnings,
        vec![NativePlanWarning::MemberMajorUnavailable {
            service: ServiceType::PostgreSQL,
            major: "19".to_string(),
            fallback: None,
        }]
    );
}

#[test]
fn an_env_port_another_process_listens_on_installs_beside_it_and_moves_the_env() {
    // A MySQL of Homebrew holds 3306: Fadogen knows no service there, and an
    // instance installed on that port could not start.
    let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
    let listening = [3306, 3307].into();
    let plan = build_plan(&NativePlanInputs {
        listening: &listening,
        ..inputs(&derived, &macos_metadata())
    });
    assert_eq!(plan.installs[0].port, 3308);
    assert_eq!(plan.env_writes[0].port, 3308);
    assert_eq!(plan.instances, vec!["mariadb-12".to_string()]);
}

#[test]
fn an_installed_instance_is_joined_whatever_listens_on_its_port() {
    // It is most often the one listening there. A stranger in its place is
    // told apart when the instance is started, before anything is written.
    let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
    let installed = [service(ServiceType::MariaDB, "12", 3306)];
    let listening = [3306].into();
    let plan = build_plan(&NativePlanInputs {
        installed: &installed,
        listening: &listening,
        ..inputs(&derived, &macos_metadata())
    });
    assert!(plan.is_empty(), "{plan:?}");
    assert_eq!(plan.instances, vec!["mariadb-12".to_string()]);
}

/// What a native project writes to, `laravel` on the MariaDB of 3306 unless
/// the test says otherwise.
fn neighbour(project: &str) -> NeighbourDatabase {
    NeighbourDatabase {
        project: project.to_string(),
        engine: DatabaseEngine::MariaDb,
        port: 3306,
        database: "laravel".to_string(),
    }
}

#[test]
fn a_database_other_native_projects_address_is_never_replaced_without_consent() {
    // Laravel names every database `laravel` out of the box: the copy back
    // would replace the one the neighbours go on writing to.
    let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\nDB_DATABASE=laravel\n");
    let installed = [service(ServiceType::MariaDB, "12", 3306)];
    let neighbours = [
        neighbour("blog"),
        NeighbourDatabase {
            port: 3307,
            ..neighbour("elsewhere")
        },
        NeighbourDatabase {
            database: "shop".to_string(),
            ..neighbour("shop")
        },
        NeighbourDatabase {
            engine: DatabaseEngine::MySql,
            ..neighbour("other-engine")
        },
    ];
    let metadata = macos_metadata();
    let back = NativePlanInputs {
        installed: &installed,
        neighbours: &neighbours,
        deposited_database: Some((DatabaseEngine::MariaDb, "12".to_string())),
        ..inputs(&derived, &metadata)
    };
    let plan = build_plan(&back);
    assert_eq!(
        plan.warnings,
        vec![NativePlanWarning::SharedDatabase {
            service: ServiceType::MariaDB,
            database: "laravel".to_string(),
            projects: vec!["blog".to_string()],
        }]
    );
    assert!(plan.require_consent(false).is_err());
    assert!(plan.require_consent(true).is_ok());

    // Nothing is replaced when nothing is copied: a member never filled
    // comes back without its data.
    let never_filled = build_plan(&NativePlanInputs {
        copy_due: CopyDue {
            database: true,
            cache: false,
        },
        ..back
    });
    assert!(
        !never_filled
            .warnings
            .iter()
            .any(|warning| matches!(warning, NativePlanWarning::SharedDatabase { .. })),
        "{:?}",
        never_filled.warnings
    );
}
