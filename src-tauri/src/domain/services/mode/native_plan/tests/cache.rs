use super::*;

#[test]
fn the_cache_member_comes_back_on_the_engine_and_major_its_deposit_records() {
    // The `.env` only ever says `redis`: the deposited member is what
    // names Valkey, and the major it carries is the one to install.
    let derived = laravel("CACHE_STORE=redis\nREDIS_HOST=127.0.0.1\nREDIS_PORT=6379\n");
    let plan = build_plan(&NativePlanInputs {
        deposited_cache: Some((CacheEngine::Valkey, "9".to_string())),
        ..inputs(&derived, &macos_metadata())
    });
    assert_eq!(
        plan.installs,
        vec![NativeInstall {
            service_type: ServiceType::Valkey,
            major: "9".to_string(),
            port: 6379,
        }]
    );
    assert_eq!(plan.env_writes, vec![]);
}

#[test]
fn a_cache_instance_listening_elsewhere_moves_the_env() {
    let derived = laravel("CACHE_STORE=redis\nREDIS_HOST=127.0.0.1\nREDIS_PORT=6379\n");
    let installed = [service(ServiceType::Redis, "8", 6380)];
    let plan = build_plan(&NativePlanInputs {
        installed: &installed,
        ..inputs(&derived, &macos_metadata())
    });
    assert_eq!(plan.installs, vec![]);
    assert_eq!(
        plan.env_writes,
        vec![EnvWrite {
            key: "REDIS_PORT".to_string(),
            value: "6380".to_string(),
            port: 6380,
        }]
    );
}

#[test]
fn a_cache_engine_the_platform_has_no_binary_for_comes_back_as_redis() {
    // The metadata decides, never the platform's name: a project whose
    // pod runs Valkey comes back to a Redis on its `.env` port, and its
    // keys stay in the pod's volume.
    let derived = laravel("CACHE_STORE=redis\nREDIS_HOST=127.0.0.1\nREDIS_PORT=6379\n");
    let plan = build_plan(&NativePlanInputs {
        deposited_cache: Some((CacheEngine::Valkey, "9".to_string())),
        typesense_available: false,
        garage_available: false,
        ..inputs(&derived, &windows_metadata())
    });
    assert_eq!(
        plan.installs,
        vec![NativeInstall {
            service_type: ServiceType::Redis,
            major: "8".to_string(),
            port: 6379,
        }]
    );
    assert_eq!(plan.env_writes, vec![]);
    assert_eq!(
        plan.warnings,
        vec![NativePlanWarning::CacheNotCopied {
            pod_service: ServiceType::Valkey,
            pod_major: "9".to_string(),
            native_service: ServiceType::Redis,
            native_major: "8".to_string(),
        }]
    );
}

#[test]
fn a_cache_member_comes_back_beside_the_native_instance_of_the_other_engine() {
    // The pod runs Valkey and a native Redis holds the `.env` port: the
    // member carries the keys, so it decides, and the plan installs its
    // engine on a free port beside that Redis, writing the move to the
    // `.env` (ADR 0025). Nothing stays behind, so nothing is warned.
    let derived = laravel("CACHE_STORE=redis\nREDIS_HOST=127.0.0.1\nREDIS_PORT=6379\n");
    let installed = [service(ServiceType::Redis, "8", 6379)];
    let plan = build_plan(&NativePlanInputs {
        installed: &installed,
        deposited_cache: Some((CacheEngine::Valkey, "9".to_string())),
        ..inputs(&derived, &macos_metadata())
    });
    assert_eq!(
        plan.installs,
        vec![NativeInstall {
            service_type: ServiceType::Valkey,
            major: "9".to_string(),
            port: 6380,
        }]
    );
    assert_eq!(
        plan.env_writes,
        vec![EnvWrite {
            key: "REDIS_PORT".to_string(),
            value: "6380".to_string(),
            port: 6380,
        }]
    );
    assert_eq!(plan.warnings, vec![]);
}

#[test]
fn a_cache_coming_back_on_its_own_engine_and_major_says_nothing() {
    let derived = laravel("CACHE_STORE=redis\nREDIS_HOST=127.0.0.1\nREDIS_PORT=6379\n");
    let installed = [service(ServiceType::Valkey, "9", 6379)];
    let plan = build_plan(&NativePlanInputs {
        installed: &installed,
        deposited_cache: Some((CacheEngine::Valkey, "9".to_string())),
        ..inputs(&derived, &macos_metadata())
    });
    assert!(plan.is_empty());
}

#[test]
fn keys_nothing_tells_apart_stay_where_they_are_in_either_direction() {
    // The prefix of a project's keys is the only thing that tells them
    // from another project's inside an instance both modes share: a
    // configuration giving them none carries none of them, and the
    // plan says so at every passage, it is shown going out as much as
    // coming back (ADR 0025).
    let installed = [service(ServiceType::Redis, "8", 6379)];
    let metadata = macos_metadata();
    let plan = |derived: &DerivedServices| {
        build_plan(&NativePlanInputs {
            derived,
            installed: &installed,
            listening: const { &std::collections::BTreeSet::new() },
            neighbours: &[],
            deposited_database: None,
            deposited_cache: Some((CacheEngine::Redis, "8".to_string())),
            copy_due: CopyDue::default(),
            metadata: &metadata,
            typesense_available: true,
            garage_available: true,
            php: PhpLine::Installed,
        })
    };
    let unknown =
        env_services::derive_services("REDIS_URL=redis://127.0.0.1:6379\n", Dialect::Symfony);
    assert_eq!(
        plan(&unknown).warnings,
        vec![NativePlanWarning::CachePrefixesUnknown]
    );
    // A Laravel project's own prefixes say it all, and the plan has
    // nothing to warn about.
    let known = env_services::derive_services(
        "APP_NAME=Laravel\nCACHE_STORE=redis\nREDIS_PORT=6379\n",
        Dialect::Laravel,
    );
    assert_eq!(plan(&known).warnings, vec![]);
}
