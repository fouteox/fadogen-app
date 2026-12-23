use super::*;

#[test]
fn shared_services_the_platform_has_no_binary_for_warn_without_blocking() {
    // Typesense and Garage stay native in both modes where a binary
    // exists; where none does, they are pod members and do not come
    // back. The switch still goes through (ADR 0025).
    let derived = laravel(
        "SCOUT_DRIVER=typesense\nTYPESENSE_HOST=127.0.0.1\nTYPESENSE_PORT=8108\n\
             AWS_ENDPOINT=http://127.0.0.1:3900\n",
    );
    let plan = build_plan(&NativePlanInputs {
        typesense_available: false,
        garage_available: false,
        ..inputs(&derived, &windows_metadata())
    });
    assert_eq!(plan.installs, vec![]);
    assert_eq!(
        plan.warnings,
        vec![
            NativePlanWarning::SharedServiceUnavailable {
                service: SharedService::Typesense,
            },
            NativePlanWarning::SharedServiceUnavailable {
                service: SharedService::Garage,
            },
        ]
    );
}

#[test]
fn a_shared_service_with_a_binary_here_says_nothing() {
    let derived = laravel("SCOUT_DRIVER=typesense\nTYPESENSE_HOST=127.0.0.1\n");
    let plan = build_plan(&inputs(&derived, &macos_metadata()));
    assert_eq!(plan.warnings, vec![]);
}

/// The project the platform cases are read on: a cache, Typesense and
/// Garage.
fn project_using_every_platform_service() -> DerivedServices {
    laravel(
        "CACHE_STORE=redis\nREDIS_HOST=127.0.0.1\nREDIS_PORT=6379\n\
             SCOUT_DRIVER=typesense\nTYPESENSE_HOST=127.0.0.1\nTYPESENSE_PORT=8108\n\
             AWS_ENDPOINT=http://127.0.0.1:3900\n",
    )
}

#[test]
fn a_valkey_build_a_form_reads_as_missing_is_a_cache_the_plan_leaves_behind() {
    // The shared services travel as the command layer's own probes, the
    // same booleans on both sides. Valkey is the one fact read twice,
    // by the form and by the plan, so it is the one held here: on every
    // bench, a build the form says is missing is a Valkey member whose
    // keys the plan leaves in the pod, whatever it lands on.
    let derived = project_using_every_platform_service();
    let neither_engine = metadata(&[("mariadb", &["12"])]);
    for metadata in [windows_metadata(), macos_metadata(), neither_engine] {
        let builds = NativeBuilds::read(&metadata, true, true);
        let plan = build_plan(&NativePlanInputs {
            deposited_cache: Some((CacheEngine::Valkey, "9".to_string())),
            typesense_available: builds.typesense,
            garage_available: builds.garage,
            ..inputs(&derived, &metadata)
        });
        let leaves_the_cache_behind = plan.warnings.iter().any(|warning| {
            matches!(
                warning,
                NativePlanWarning::CacheNotCopied { .. }
                    | NativePlanWarning::MemberMajorUnavailable {
                        service: ServiceType::Valkey,
                        ..
                    }
            )
        });
        assert_eq!(!builds.valkey, leaves_the_cache_behind);
    }
    assert!(!NativeBuilds::read(&windows_metadata(), true, true).valkey);
    assert!(NativeBuilds::read(&macos_metadata(), true, true).valkey);
}

#[test]
fn the_project_that_warns_three_times_on_windows_says_nothing_on_macos() {
    // The same project on both benches, a Valkey member, Typesense and
    // Garage: only the metadata differs, and the platform that serves
    // every binary installs the member's own engine and warns of
    // nothing.
    let derived = project_using_every_platform_service();
    let plan_on = |metadata: &ServicesMetadata, shared_available: bool| {
        build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &[],
            listening: const { &std::collections::BTreeSet::new() },
            neighbours: &[],
            deposited_database: None,
            deposited_cache: Some((CacheEngine::Valkey, "9".to_string())),
            copy_due: CopyDue::default(),
            metadata,
            typesense_available: shared_available,
            garage_available: shared_available,
            php: PhpLine::Installed,
        })
    };

    let windows = plan_on(&windows_metadata(), false);
    assert_eq!(
        windows.warnings,
        vec![
            NativePlanWarning::CacheNotCopied {
                pod_service: ServiceType::Valkey,
                pod_major: "9".to_string(),
                native_service: ServiceType::Redis,
                native_major: "8".to_string(),
            },
            NativePlanWarning::SharedServiceUnavailable {
                service: SharedService::Typesense,
            },
            NativePlanWarning::SharedServiceUnavailable {
                service: SharedService::Garage,
            },
        ]
    );
    // None of them blocks: the developer's validation lets it through.
    assert!(windows.require_consent(true).is_ok());

    let macos = plan_on(&macos_metadata(), true);
    assert_eq!(
        macos.installs,
        vec![NativeInstall {
            service_type: ServiceType::Valkey,
            major: "9".to_string(),
            port: 6379,
        }]
    );
    assert_eq!(macos.warnings, vec![]);
}
