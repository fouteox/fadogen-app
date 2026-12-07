//! The link between a project and the native side (ADR 0025).
//!
//! The native instance of a project is the installed service of the engine
//! its `.env` names that listens on the port that `.env` names. It settles
//! the major the project's pod member carries, and for the cache the
//! engine, for a project that has never been deposited, which is a native
//! project entering a pod for the first time. A member already deposited
//! carries its own major, and its own engine where the `.env` cannot name
//! one: it holds the data, and its volume is keyed by what it runs
//! (ADR 0025). Nothing here is persisted: every rule derives from the
//! `.env`, the installed services and the already deposited member.
//!
//! These rules are pure on purpose: the pod resolution feeds them from the
//! database, and the native switch plan feeds them from a read-only
//! snapshot, both reading the same answers.

use crate::domain::services::datastore::model::{ServiceType, ServiceVersion};
use crate::domain::units::catalog::{self, CacheEngine, DatabaseEngine};

/// The installed service type a database engine runs as natively.
pub fn database_service_type(engine: DatabaseEngine) -> ServiceType {
    match engine {
        DatabaseEngine::MariaDb => ServiceType::MariaDB,
        DatabaseEngine::MySql => ServiceType::MySQL,
        DatabaseEngine::PostgreSql => ServiceType::PostgreSQL,
    }
}

/// The installed service type a cache engine runs as natively.
pub fn cache_service_type(engine: CacheEngine) -> ServiceType {
    match engine {
        CacheEngine::Redis => ServiceType::Redis,
        CacheEngine::Valkey => ServiceType::Valkey,
    }
}

/// The project's native instance among `services`: the installed service of
/// one of `types` that listens on `port` (ADR 0025). The `.env` is the only
/// source, it names an engine and a port, never a version, and the
/// installed services hold one row per engine and major.
pub fn native_instance<'a>(
    services: &'a [ServiceVersion],
    types: &[ServiceType],
    port: u16,
) -> Option<&'a ServiceVersion> {
    services
        .iter()
        .find(|service| types.contains(&service.service_type) && service.port == port)
}

/// The redis-protocol flavour of a project's cache member and the major it
/// carries, in the order ADR 0025 fixes.
///
/// `born` is the developer's own choice at a container creation, which has
/// neither a native instance nor a deposit yet: it travels to the first
/// deposit and settles the engine there, so it outranks the rest for that
/// one gesture. Then `deposited`, the engine and major read back from the
/// member already deposited, the reference copy being the state itself
/// (ADR 0017): that member holds the keys, so it decides. Then the
/// project's native instance, whose flavour the `.env` cannot name, it
/// only ever says `redis`, which settles a project that has no deposit at
/// all, the one case where a copy crosses. Redis otherwise.
pub fn resolve_cache(
    services: &[ServiceVersion],
    port: u16,
    deposited: Option<&(CacheEngine, String)>,
    born: Option<CacheEngine>,
) -> (CacheEngine, String) {
    let native = native_instance(services, &[ServiceType::Redis, ServiceType::Valkey], port);
    if let Some(engine) = born {
        // The birth choice names the engine; its major still comes from an
        // instance of THAT engine when the machine already runs one.
        let major = native
            .filter(|service| service.service_type == cache_service_type(engine))
            .map(|service| service.major.clone())
            .unwrap_or_else(|| catalog::highest_cache_major(engine).to_string());
        return (engine, major);
    }
    // The deposit carries its own engine and major: the member already runs
    // them, and its volume is keyed by them. A major the catalog has stopped
    // pinning refuses the project rather than silently moving its data
    // directory, and its way out is the switch back native, which copies.
    if let Some(member) = deposited {
        return member.clone();
    }
    if let Some(service) = native {
        let engine = match service.service_type {
            ServiceType::Valkey => CacheEngine::Valkey,
            _ => CacheEngine::Redis,
        };
        return (engine, service.major.clone());
    }
    (
        CacheEngine::Redis,
        catalog::highest_cache_major(CacheEngine::Redis).to_string(),
    )
}

/// The major a project's database member carries, in the order ADR 0025
/// fixes.
///
/// `deposited` is the member already deposited, which holds the rows and
/// whose volume is keyed by its major: it decides, so an instance of
/// another major taking the `.env` port does not move the project's data
/// directory. A deposit of another engine lends nothing, the `.env` names
/// the engine, and the major of one means nothing to the other.
///
/// Then the project's native instance, which settles a project with no
/// deposit at all, the one case where a copy crosses. Then the highest
/// major the catalog pins: a `.env` naming an engine no instance runs, or
/// a port no installed service listens on, falls back the same way. The
/// native side is never assumed installed.
pub fn database_major(
    services: &[ServiceVersion],
    engine: DatabaseEngine,
    port: u16,
    deposited: Option<&(DatabaseEngine, String)>,
) -> String {
    if let Some((_, major)) = deposited.filter(|(deposited_engine, _)| *deposited_engine == engine)
    {
        return major.clone();
    }
    native_instance(services, &[database_service_type(engine)], port)
        .map(|service| service.major.clone())
        .unwrap_or_else(|| catalog::highest_database_major(engine).to_string())
}

/// Whether a project's pod carries a shared service, Typesense or Garage,
/// as a member of its own (ADR 0025).
///
/// Never for a project whose `.env` does not use the service. Then the
/// member already deposited decides, as it does for the cache: it holds the
/// data, and the fact below comes from a network probe that answers
/// "served" whenever it gets no answer, so a host gone offline must not
/// redeposit its pod without the member it runs. With no deposit, the
/// platform's native build decides: the pod joins a native service on the
/// gateway, and carries the service itself where there is none to join.
pub fn shared_member(uses: bool, deposited: bool, native_build: bool) -> bool {
    uses && (deposited || !native_build)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_service_is_a_member_only_where_no_native_build_serves_it() {
        // (uses, deposited, native build) -> member.
        for (uses, deposited, native_build, member) in [
            // macOS and Linux: a native build, the gateway leads to it.
            (true, false, true, false),
            // Windows: none, the pod carries the service.
            (true, false, false, true),
            // A deposited member outlives an unanswered probe, which reads
            // as a native build, and a build published since.
            (true, true, true, true),
            (true, true, false, true),
            // A `.env` that dropped the service drops the member, whatever
            // was deposited.
            (false, true, false, false),
            (false, false, false, false),
        ] {
            assert_eq!(
                shared_member(uses, deposited, native_build),
                member,
                "uses {uses}, deposited {deposited}, native build {native_build}"
            );
        }
    }

    fn service(service_type: ServiceType, major: &str, port: u16) -> ServiceVersion {
        ServiceVersion::new(service_type, major, "0.0.0", "sha", port)
    }

    #[test]
    fn a_project_without_a_native_instance_takes_the_highest_pinned_major() {
        // The native side is never assumed installed: a user who only ever
        // creates container projects installs no engine at all (ADR 0025).
        // A port no installed service listens on falls back the same way.
        let services = [service(ServiceType::MariaDB, "10", 3306)];
        assert_eq!(
            database_major(&[], DatabaseEngine::PostgreSql, 5432, None),
            "19"
        );
        assert_eq!(
            database_major(&services, DatabaseEngine::MariaDb, 3399, None),
            "12"
        );
        assert_eq!(
            database_major(&services, DatabaseEngine::MySql, 3306, None),
            "9"
        );
    }

    #[test]
    fn the_database_major_follows_the_deposit_before_the_native_instance() {
        // The member holds the rows and its volume is keyed by its major,
        // so a native instance of another major taking the `.env` port does
        // not move it (ADR 0025). Without a deposit the instance decides,
        // which is a native project entering a pod for the first time, the
        // one case where a copy crosses.
        let mariadb11 = [service(ServiceType::MariaDB, "11", 3306)];
        let deposited = (DatabaseEngine::MariaDb, "12".to_string());
        assert_eq!(
            database_major(&mariadb11, DatabaseEngine::MariaDb, 3306, Some(&deposited)),
            "12"
        );
        assert_eq!(
            database_major(&mariadb11, DatabaseEngine::MariaDb, 3306, None),
            "11"
        );
        // A `.env` that changed engine leaves a deposit of the old one
        // behind: it lends nothing, the major of one engine meaning
        // nothing to the other.
        assert_eq!(
            database_major(&[], DatabaseEngine::PostgreSql, 5432, Some(&deposited)),
            "19"
        );
    }

    #[test]
    fn the_cache_engine_follows_the_deposit_then_the_native_instance_then_redis() {
        // Order of ADR 0025: the engine read back from the deposited
        // member, else the native instance's own flavour, else Redis. The
        // member is what holds the keys, so an instance of the other
        // flavour listening on the `.env` port no longer takes it over.
        let redis = [service(ServiceType::Redis, "8", 6379)];
        assert_eq!(
            resolve_cache(
                &redis,
                6379,
                Some(&(CacheEngine::Valkey, "9".to_string())),
                None
            ),
            (CacheEngine::Valkey, "9".to_string())
        );
        // The deposit carries its own major, not the highest pinned one
        // and not the instance's: the member already runs that one and its
        // volume is keyed by it.
        assert_eq!(
            resolve_cache(
                &redis,
                6379,
                Some(&(CacheEngine::Redis, "7".to_string())),
                None
            ),
            (CacheEngine::Redis, "7".to_string())
        );
        // Without a deposit the native instance decides, which is a native
        // project entering a pod for the first time, the one case where a
        // copy crosses, and the one the rule of same version serves.
        let valkey = [service(ServiceType::Valkey, "9", 6379)];
        assert_eq!(
            resolve_cache(&valkey, 6379, None, None),
            (CacheEngine::Valkey, "9".to_string())
        );
        assert_eq!(
            resolve_cache(&[], 6379, None, None),
            (CacheEngine::Redis, "8".to_string())
        );
    }

    #[test]
    fn the_birth_choice_settles_the_cache_engine_of_a_first_deposit() {
        // A container creation that chose Valkey has no deposited copy of
        // its own: the choice travels to the first deposit, which fixes it
        //, every later resolution reads it back off that copy, on a
        // machine that runs a native Redis on the project's `.env` port as
        // much as on one that runs nothing at all.
        let redis = [service(ServiceType::Redis, "8", 6379)];
        assert_eq!(
            resolve_cache(&redis, 6379, None, Some(CacheEngine::Valkey)),
            (CacheEngine::Valkey, "9".to_string())
        );
        assert_eq!(
            resolve_cache(
                &redis,
                6379,
                Some(&(CacheEngine::Valkey, "9".to_string())),
                None
            ),
            (CacheEngine::Valkey, "9".to_string())
        );
        assert_eq!(
            resolve_cache(&[], 6379, None, Some(CacheEngine::Valkey)),
            (CacheEngine::Valkey, "9".to_string())
        );
        // A repair that replays the birth over a deposit of the other
        // engine still names the engine: the gesture outranks the copy.
        assert_eq!(
            resolve_cache(
                &[],
                6379,
                Some(&(CacheEngine::Redis, "8".to_string())),
                Some(CacheEngine::Valkey)
            ),
            (CacheEngine::Valkey, "9".to_string())
        );
    }

    #[test]
    fn the_native_instance_is_the_installed_service_of_the_engine_on_that_port() {
        // The project's native instance is the installed service of the
        // engine its `.env` names that listens on its DB_PORT (ADR 0025).
        let services = [
            service(ServiceType::MariaDB, "10", 3306),
            service(ServiceType::MariaDB, "12", 3307),
            service(ServiceType::PostgreSQL, "16", 3307),
        ];
        assert_eq!(
            database_major(&services, DatabaseEngine::MariaDb, 3307, None),
            "12"
        );
        assert_eq!(
            database_major(&services, DatabaseEngine::MariaDb, 3306, None),
            "10"
        );
    }
}
