use super::super::*;

#[test]
fn quoted_values_are_unquoted_like_phpdotenv_reads_them() {
    let env = "DB_CONNECTION=\"mariadb\"\nDB_PASSWORD='p w'\nDB_DATABASE=\"my app\"\n";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.password, "p w");
    assert_eq!(database.database, "my app");
}

#[test]
fn a_quoted_value_keeps_its_hash_and_drops_a_trailing_comment() {
    // phpdotenv ends a quoted value at its closing quote: an inline
    // comment after it is dropped, and a hash inside the quotes belongs
    // to the value. The unquoting must run on the same boundaries, or
    // the container credential silently diverges from what the app reads.
    let env = "\
DB_CONNECTION=\"mariadb\" # the engine
DB_PASSWORD=\"s3cret\" # my password
DB_DATABASE=\"my #1 app\"
";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.engine, DatabaseEngine::MariaDb);
    assert_eq!(database.password, "s3cret");
    assert_eq!(database.database, "my #1 app");
}

#[test]
fn an_unquoted_value_ends_at_the_first_hash_even_unspaced() {
    // phpdotenv's unquoted state enters the comment on any `#` token,
    // spaced or not.
    let env = "DB_CONNECTION=mariadb\nDB_DATABASE=myapp#prod\n";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.database, "myapp");
}

#[test]
fn double_quoted_escapes_are_processed_like_phpdotenv() {
    // phpdotenv unescapes \" \\ \$ and \f \n \r \t \v inside double
    // quotes; single quotes are verbatim. The app reads pa"ss, so the
    // container must be created with pa"ss too.
    let env = "\
DB_CONNECTION=mariadb
DB_PASSWORD=\"pa\\\"ss\"
DB_DATABASE=\"a\\\\b\"
DB_USERNAME='a\\b'
";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.password, "pa\"ss");
    assert_eq!(database.database, "a\\b");
    assert_eq!(database.username, "a\\b");
}

#[test]
fn nested_references_resolve_like_phpdotenv() {
    // ${name} resolves against the keys already defined above it
    // (sequential, first-wins), in unquoted and double-quoted values;
    // single quotes are verbatim, exactly phpdotenv's Resolver, which
    // Laravel runs before connecting.
    let env = "\
DB_SECRET=hunter2
DB_CONNECTION=mariadb
DB_PASSWORD=\"${DB_SECRET}\"
DB_DATABASE=${DB_SECRET}_db
DB_USERNAME='${DB_SECRET}'
";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.password, "hunter2");
    assert_eq!(database.database, "hunter2_db");
    assert_eq!(database.username, "${DB_SECRET}");
}

#[test]
fn an_undefined_or_later_reference_stays_literal() {
    // phpdotenv's Resolver leaves an unresolvable ${name} as is, and the
    // immutable repository resolves strictly top-down: a reference to a
    // key defined later is undefined at resolution time.
    let env = "DB_CONNECTION=mariadb\nDB_PASSWORD=${LATER}\nLATER=x\n";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.password, "${LATER}");
}

#[test]
fn an_escaped_dollar_is_never_resolved() {
    // \$ in a double-quoted value is a literal dollar (phpdotenv's
    // escape state emits it unmarked), so the sequence it starts must
    // not be treated as a reference.
    let env = "DB_SECRET=hunter2\nDB_CONNECTION=mariadb\nDB_PASSWORD=\"\\${DB_SECRET}\"\n";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.password, "${DB_SECRET}");
}

#[test]
fn laravel_null_and_empty_sentinels_are_normalized() {
    // Laravel's Env::get turns the reserved words into their PHP values
    // after phpdotenv parsing, case-insensitively, quoted or not:
    // null/(null) reads as null (no AUTH sent, engine defaults), and
    // empty/(empty) as an empty string. REDIS_PASSWORD=null is the
    // stock laravel .env.example line: it must not become
    // `--requirepass null`.
    let derived = derive_services(
        "SESSION_DRIVER=redis\nREDIS_PASSWORD=null\n",
        Dialect::Laravel,
    );
    assert_eq!(derived.cache.expect("cache derived").password, "");

    let derived = derive_services(
        "SESSION_DRIVER=redis\nREDIS_PASSWORD=\"Null\"\n",
        Dialect::Laravel,
    );
    assert_eq!(derived.cache.expect("cache derived").password, "");

    let env = "DB_CONNECTION=mariadb\nDB_PASSWORD=(null)\nDB_DATABASE=empty\nDB_USERNAME=NULL\n";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.password, "");
    assert_eq!(database.database, "");
    // A null username falls back to the Laravel default, like an absent
    // key.
    assert_eq!(database.username, "root");
}

#[test]
fn laravel_boolean_sentinels_read_as_their_string_coercion() {
    // Env::get also converts true/(true) and false/(false); PHP then
    // string-coerces the boolean on the PDO boundary: false becomes ""
    // and true becomes "1". The container must be bootstrapped with
    // what the app will actually send.
    let env = "DB_CONNECTION=mariadb\nDB_PASSWORD=false\n";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.password, "");

    let env = "DB_CONNECTION=mariadb\nDB_PASSWORD=\"(True)\"\n";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.password, "1");
}

#[test]
fn a_quoted_value_spanning_physical_lines_is_read_whole() {
    // phpdotenv accepts quoted values across physical lines; a
    // line-by-line split would truncate the credential and initialize
    // the database with a different password than the app reads.
    let env = "\
DB_CONNECTION=mariadb
DB_PASSWORD=\"line1
line2\"
DB_DATABASE=myapp
";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.password, "line1\nline2");
    // The keys after the multiline value still parse.
    assert_eq!(database.database, "myapp");
}

#[test]
fn symfony_resolves_unbraced_references_laravel_does_not() {
    // symfony/dotenv expands both $VAR and ${VAR}; phpdotenv only the
    // braced form. The dialect comes from the caller, which knows the
    // framework.
    let env = "DB_SCHEME=pgsql\nDATABASE_URL=\"$DB_SCHEME://root@127.0.0.1:5433/app\"\n";
    let database = derive_services(env, Dialect::Symfony)
        .database
        .expect("database derived");
    assert_eq!(database.engine, DatabaseEngine::PostgreSql);
    assert_eq!(database.port, 5433);

    let env = "X=pgsql\nDB_PASSWORD=\"a$Xb\"\nDB_CONNECTION=mariadb\n";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.password, "a$Xb");
}

#[test]
fn the_last_occurrence_of_a_key_wins() {
    // phpdotenv's ImmutableWriter only protects variables that existed
    // before the load (the process environment): a key repeated inside
    // the same file is rewritten by the same load, so the later entry
    // is the one the app reads.
    let env = "DB_CONNECTION=mariadb\nDB_CONNECTION=pgsql\n";
    assert_eq!(
        derive_services(env, Dialect::Laravel)
            .database
            .expect("database")
            .engine,
        DatabaseEngine::PostgreSql
    );
}

#[test]
fn comments_export_prefixes_and_inline_comments_are_handled() {
    let env = "\
# database block
export DB_CONNECTION=mariadb
DB_DATABASE=myapp # the main schema
";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.engine, DatabaseEngine::MariaDb);
    assert_eq!(database.database, "myapp");
}
