use super::*;

#[test]
fn the_return_copy_reads_the_state_the_plan_has_just_settled() {
    // The `.env` was rewritten and the instance installed before this
    // point: the copy addresses the port the file now names, on the
    // member's own major, with the administrator that member's volume
    // was bootstrapped with (ADR 0025).
    let dir = tempfile::tempdir().unwrap();
    let inputs = native_inputs(3307, vec![installed_mariadb("11", 3307)]);
    // The member's volume was bootstrapped, so its credential is on
    // disk: that is what the copy reads.
    let bootstrapped = database::administrator_password(
        dir.path(),
        "app",
        "ab123456",
        DatabaseEngine::MariaDb,
        "11",
    )
    .unwrap();
    let read = NativeReturnCopy::read(&inputs, dir.path(), Platform::MACOS_ARM64)
        .unwrap()
        .expect("the data can cross");
    let copy = read.copy(dir.path());
    assert_eq!(copy.direction, CopyDirection::ToNative);
    assert_eq!(copy.member.port, 3307);
    assert_eq!(copy.member.major, "11");
    assert_eq!(copy.member.database, "app");
    assert_eq!(copy.member.username, "app");
    assert_eq!(copy.member.password, "secret");
    assert_eq!(copy.member.administrator_password, bootstrapped);
}

#[test]
fn nothing_crosses_back_to_an_instance_of_another_major() {
    // The rule of same version is what lets a logical copy cross: the
    // plan warned, and the switch goes through without a copy.
    let dir = tempfile::tempdir().unwrap();
    let inputs = native_inputs(3307, vec![installed_mariadb("12", 3307)]);
    assert!(
        NativeReturnCopy::read(&inputs, dir.path(), Platform::MACOS_ARM64)
            .unwrap()
            .is_none()
    );
    // Nor to a machine where the instance moved off the `.env` port.
    let inputs = native_inputs(3307, vec![installed_mariadb("11", 3306)]);
    assert!(
        NativeReturnCopy::read(&inputs, dir.path(), Platform::MACOS_ARM64)
            .unwrap()
            .is_none()
    );
    // Nor for a project whose pod never deposited a database member.
    let mut inputs = native_inputs(3307, vec![installed_mariadb("11", 3307)]);
    inputs.deposited_database = None;
    assert!(
        NativeReturnCopy::read(&inputs, dir.path(), Platform::MACOS_ARM64)
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_mysql_project_is_handed_the_copy_of_its_member() {
    // MySQL crosses on the shared frame since #145, the last engine to
    // join it: the door lets it through on the rule of same major, with
    // the member's own bootstrap credential and the port the `.env`
    // names.
    let dir = tempfile::tempdir().unwrap();
    let inputs = engine_inputs(
        DatabaseEngine::MySql,
        "9",
        3306,
        vec![installed_service(
            crate::domain::services::datastore::model::ServiceType::MySQL,
            "9",
            3306,
        )],
    );
    let bootstrapped =
        database::administrator_password(dir.path(), "app", "ab123456", DatabaseEngine::MySql, "9")
            .unwrap();
    let read = NativeReturnCopy::read(&inputs, dir.path(), Platform::MACOS_ARM64)
        .unwrap()
        .expect("the data can cross");
    let copy = read.copy(dir.path());
    assert_eq!(copy.member.engine, DatabaseEngine::MySql);
    assert_eq!(copy.member.major, "9");
    assert_eq!(copy.member.port, 3306);
    assert_eq!(copy.member.database, "app");
    assert_eq!(copy.member.administrator_password, bootstrapped);
}

#[test]
fn a_postgresql_project_is_handed_the_copy_of_its_member() {
    // PostgreSQL crosses on the shared frame since #143: the door lets
    // it through on the rule of same major, with the member's own
    // bootstrap credential and the port the `.env` names.
    let dir = tempfile::tempdir().unwrap();
    let inputs = engine_inputs(
        DatabaseEngine::PostgreSql,
        "17",
        5432,
        vec![installed_service(
            crate::domain::services::datastore::model::ServiceType::PostgreSQL,
            "17",
            5432,
        )],
    );
    let bootstrapped = database::administrator_password(
        dir.path(),
        "app",
        "ab123456",
        DatabaseEngine::PostgreSql,
        "17",
    )
    .unwrap();
    let read = NativeReturnCopy::read(&inputs, dir.path(), Platform::MACOS_ARM64)
        .unwrap()
        .expect("the data can cross");
    let copy = read.copy(dir.path());
    assert_eq!(copy.member.engine, DatabaseEngine::PostgreSql);
    assert_eq!(copy.member.major, "17");
    assert_eq!(copy.member.port, 5432);
    assert_eq!(copy.member.database, "app");
    assert_eq!(copy.member.administrator_password, bootstrapped);
}

#[test]
fn a_member_whose_administrator_was_never_written_crosses_nothing() {
    // The administrator is bootstrapped with the member's volume: no
    // file means no member ever ran, so there is nothing to read. Making
    // a fresh one here would hand the copy a credential no server knows.
    let dir = tempfile::tempdir().unwrap();
    let inputs = native_inputs(3307, vec![installed_mariadb("11", 3307)]);
    assert!(
        NativeReturnCopy::read(&inputs, dir.path(), Platform::MACOS_ARM64)
            .unwrap()
            .is_none()
    );
    assert!(
        !dir.path().join(".database").exists(),
        "reading a plan must not write a credential"
    );
    // With the member's own credential on disk, the copy is built.
    let expected = database::administrator_password(
        dir.path(),
        "app",
        "ab123456",
        DatabaseEngine::MariaDb,
        "11",
    )
    .unwrap();
    let read = NativeReturnCopy::read(&inputs, dir.path(), Platform::MACOS_ARM64)
        .unwrap()
        .expect("the data can cross");
    assert_eq!(
        read.copy(dir.path()).member.administrator_password,
        expected
    );
}
