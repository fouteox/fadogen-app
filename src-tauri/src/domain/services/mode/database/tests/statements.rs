use super::super::scripts::{mysql_sql, postgres_sql};
use super::*;
#[test]
fn control_characters_in_names_are_rejected_before_sql() {
    let mut database = pod(DatabaseEngine::PostgreSql).database.unwrap();
    for name in ["line\nfeed", "carriage\rreturn", "a\tname", "nul\0byte"] {
        database.username = name.into();
        assert!(validate(&database).is_err());
    }
    database.username = "slash\\and\"quote".into();
    database.password = "a\nmultiline password".into();
    assert!(validate(&database).is_ok());
}

#[test]
fn readiness_uses_the_client_binary_provided_by_each_image() {
    for (engine, executable) in [
        (DatabaseEngine::MariaDb, "mariadb-admin"),
        (DatabaseEngine::MySql, "mysqladmin"),
        (DatabaseEngine::PostgreSql, "pg_isready"),
    ] {
        let db = pod(engine).database.unwrap();
        let script = String::from_utf8(reconciliation_script(&db).unwrap().render()).unwrap();
        let ready = script
            .lines()
            .find(|line| line.starts_with("ready() { "))
            .unwrap();
        assert!(
            ready.contains(executable) || script.contains(&format!("MYSQLADMIN='{executable}'")),
            "{engine:?}: {script}"
        );
    }
}

#[test]
fn the_hba_rules_are_written_where_the_server_says_they_live() {
    // PGDATA is not the mount point: the postgres 18 image mounts
    // /var/lib/postgresql and keeps its data under
    // /var/lib/postgresql/18/docker, where 14 to 17 mount the data
    // directory itself. A path spelled out here writes the rules where
    // no server reads them, and the reconciliation dies on the move.
    let script = String::from_utf8(
        reconciliation_script(&pod(DatabaseEngine::PostgreSql).database.unwrap())
            .unwrap()
            .render(),
    )
    .unwrap();
    assert!(script.contains("SHOW hba_file;"));
    assert!(
        !script.contains("/var/lib/postgresql"),
        "the server names its own file: {script}"
    );
}

#[test]
fn postgres_database_names_are_not_connection_strings() {
    let mut database = pod(DatabaseEngine::PostgreSql).database.unwrap();
    database.database = "host=127.0.0.1 port=1".into();
    let script = String::from_utf8(reconciliation_script(&database).unwrap().render()).unwrap();
    assert!(script.contains("DB_DATABASE='host=127.0.0.1 port=1'\n"));
    assert!(script.contains("PGDATABASE=$DB_DATABASE psql"));
    assert!(!script.contains("-d \"$DB_DATABASE\""));
}

#[test]
fn sql_handles_identifiers_and_values_without_destructive_statements() {
    let mut db = pod(DatabaseEngine::MySql).database.unwrap();
    db.database = "a`b\"c".into();
    db.username = "o'reilly".into();
    db.password = "p'\\$()`\nEOF".into();
    let mysql = mysql_sql(&db);
    assert!(mysql.contains("`a``b\"c`"));
    assert!(mysql.contains("'o''reilly'@'127.0.0.1'"));
    assert!(mysql.contains("NO_BACKSLASH_ESCAPES"));
    let postgres = postgres_sql(&db);
    assert!(postgres.contains("ALTER ROLE \"o'reilly\""));
    assert!(postgres.contains("SET role = '_fadogen_owner'"));
    for sql in [mysql, postgres] {
        assert!(!sql.contains("DROP "));
    }
}
