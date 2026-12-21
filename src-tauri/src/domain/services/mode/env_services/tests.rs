mod cache;
mod database;
mod dotenv;
mod shared;
mod urls;

#[test]
fn compiled_starters_keep_url_identity_when_native_ports_move() {
    use super::*;
    let services = derive_compiled_services(
        "DB_CONNECTION=mysql\nDB_PORT=3310\nDB_URL=mysql://root@localhost/other\n\
         DATABASE_URL=postgres://postgres@127.0.0.1/laravel\n\
         REDIS_PORT=8000\nREDIS_URL=redis://127.0.0.1/1\n",
    );
    let database = services.database.unwrap();
    assert_eq!(database.port_key, PortKey::Url("DATABASE_URL"));
    assert_eq!(database.port, 5432);
    assert_eq!(
        database.connection_url(5444),
        "postgres://postgres@127.0.0.1:5444/laravel"
    );
    assert!(database.schema_connection.is_none());
    let cache = services.cache.unwrap();
    assert_eq!(cache.port_key, PortKey::Url("REDIS_URL"));
    assert_eq!(cache.port, 6379);
    assert_eq!(cache.prefixes, CachePrefixes::Unknown);
}
