use super::*;

#[test]
fn a_plan_that_asks_for_nothing_lets_the_switch_through() {
    let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
    let installed = [service(ServiceType::MariaDB, "11", 3306)];
    let plan = build_plan(&NativePlanInputs {
        installed: &installed,
        ..inputs(&derived, &macos_metadata())
    });
    assert!(plan.is_empty());
    assert!(plan.require_consent(false).is_ok());
}

#[test]
fn nothing_is_installed_or_written_without_the_developer_validating_it() {
    // The plan precedes every install and every write (ADR 0025): an
    // unvalidated one refuses the gesture before anything moves.
    let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
    let plan = build_plan(&inputs(&derived, &macos_metadata()));
    assert!(!plan.is_empty());
    assert!(matches!(
        plan.require_consent(false),
        Err(ServiceError::NativePlanNotAccepted)
    ));
    assert!(plan.require_consent(true).is_ok());
}

#[test]
fn a_plan_that_only_warns_still_has_to_be_seen() {
    // Typesense has no binary here: nothing installs, nothing is
    // written, and the developer still decides with that in hand.
    let derived = laravel("SCOUT_DRIVER=typesense\nTYPESENSE_HOST=127.0.0.1\n");
    let plan = build_plan(&NativePlanInputs {
        typesense_available: false,
        garage_available: false,
        ..inputs(&derived, &windows_metadata())
    });
    assert_eq!(plan.installs, vec![]);
    assert_eq!(plan.env_writes, vec![]);
    assert!(!plan.is_empty());
    assert!(matches!(
        plan.require_consent(false),
        Err(ServiceError::NativePlanNotAccepted)
    ));
}

#[test]
fn a_member_never_filled_is_announced_as_coming_back_without_a_copy() {
    // The entry failed before the member received anything, so the
    // native instance is still the only truth: nothing comes back from
    // that member, and the developer validates it (issue #205).
    let derived =
        laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\nCACHE_STORE=redis\nREDIS_PORT=6379\n");
    let installed = [
        service(ServiceType::MariaDB, "12", 3306),
        service(ServiceType::Redis, "8", 6379),
    ];
    let plan = build_plan(&NativePlanInputs {
        installed: &installed,
        deposited_database: Some((DatabaseEngine::MariaDb, "12".into())),
        deposited_cache: Some((CacheEngine::Redis, "8".into())),
        copy_due: CopyDue {
            database: true,
            cache: false,
        },
        ..inputs(&derived, &macos_metadata())
    });
    assert_eq!(
        plan.warnings,
        vec![NativePlanWarning::MemberNeverFilled {
            service: ServiceType::MariaDB
        }]
    );
    assert!(matches!(
        plan.require_consent(false),
        Err(ServiceError::NativePlanNotAccepted)
    ));
}
