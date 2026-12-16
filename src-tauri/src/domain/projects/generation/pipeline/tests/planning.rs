use super::super::{laravel::compute_active_steps, symfony::compute_symfony_active_steps};
use super::*;
#[test]
fn test_dynamic_steps_default() {
    let req = base_request();
    let steps = compute_active_steps(&req);
    // Pest is selected → configuringTests included
    // No optional packages → installingPackages excluded
    // SQLite → creatingDatabase excluded (nothing to create on a service)
    assert!(steps.contains(&"creatingProject"));
    assert!(steps.contains(&"configuringTests"));
    assert!(!steps.contains(&"installingPackages"));
    assert!(!steps.contains(&"installingBun"));
    assert!(!steps.contains(&"creatingDatabase"));
    assert_eq!(steps.len(), 9);
}

#[test]
fn test_dynamic_steps_service_database() {
    let mut req = base_request();
    req.database = Database::Mariadb;
    let steps = compute_active_steps(&req);
    assert!(steps.contains(&"creatingDatabase"));
    assert_eq!(steps.len(), 10);
    // The database must exist before `php artisan migrate` touches it,
    // and its name comes from the .env written just before.
    let env = steps
        .iter()
        .position(|s| *s == "configuringEnvironment")
        .unwrap();
    let create = steps.iter().position(|s| *s == "creatingDatabase").unwrap();
    let migrate = steps
        .iter()
        .position(|s| *s == "runningMigrations")
        .unwrap();
    assert!(env < create && create < migrate);
}

#[test]
fn test_dynamic_steps_phpunit_no_packages() {
    let mut req = base_request();
    req.testing_framework = TestingFramework::Phpunit;
    let steps = compute_active_steps(&req);
    assert!(!steps.contains(&"configuringTests"));
    assert!(!steps.contains(&"installingPackages"));
    assert_eq!(steps.len(), 8);
}

#[test]
fn test_dynamic_steps_with_packages() {
    let mut req = base_request();
    req.reverb = true;
    let steps = compute_active_steps(&req);
    assert!(steps.contains(&"installingPackages"));
    assert_eq!(steps.len(), 10);
}

#[test]
fn test_dynamic_steps_all_features() {
    let mut req = base_request();
    req.reverb = true;
    req.octane = true;
    req.scout = true;
    req.s3_storage = true;
    let steps = compute_active_steps(&req);
    assert_eq!(steps.len(), 10);
}

#[test]
fn test_symfony_steps_sqlite() {
    let req = base_symfony_request();
    let steps = compute_symfony_active_steps(&req);
    // SQLite → creatingDatabase excluded (nothing to create on a service)
    assert_eq!(
        steps,
        vec![
            "creatingProject",
            "configuringEnvironment",
            "configuringProxies",
            "initializingGit"
        ]
    );
    assert_eq!(SymfonyPipeline::step_count(&req), 4);
}

#[test]
fn test_symfony_steps_service_database() {
    let mut req = base_symfony_request();
    req.database = Database::Postgresql;
    let steps = compute_symfony_active_steps(&req);
    // The database must exist before the developer's doctrine:migrations
    // touches it, and its name comes from the .env written just before.
    assert_eq!(
        steps,
        vec![
            "creatingProject",
            "configuringEnvironment",
            "creatingDatabase",
            "configuringProxies",
            "initializingGit"
        ]
    );
}

fn installed_service(id: &str, major: &str, minor: &str, port: u16) -> ServiceVersion {
    ServiceVersion {
        id: id.into(),
        service_type: ServiceType::MariaDB,
        major: major.into(),
        minor: minor.into(),
        archive_sha256: "test-archive".into(),
        port,
        auto_start: true,
        installed_at: String::new(),
    }
}

#[test]
fn test_select_database_service_prefers_highest_major() {
    // Two installed majors: the plan starts the best installed, so the
    // resolution must follow it, not the first row returned.
    let services = vec![
        installed_service("mariadb-10", "10", "10.11.2", 3306),
        installed_service("mariadb-11", "11", "11.4.2", 3307),
    ];
    let selected = select_database_service(
        &services,
        ServiceType::MariaDB,
        &OutdatedDatastoreChoices::default(),
    )
    .unwrap();
    assert_eq!(selected.id, "mariadb-11");
}

#[test]
fn test_select_database_service_honors_start_choice() {
    // The user chose to keep the older installed service: the .env must
    // point at it, not at the newer major.
    let services = vec![
        installed_service("mariadb-10", "10", "10.11.2", 3306),
        installed_service("mariadb-11", "11", "11.4.2", 3307),
    ];
    let choices = OutdatedDatastoreChoices {
        datastores: vec![DatastoreSetup {
            service_type: ServiceType::MariaDB,
            action: DatastoreAction::Start {
                service_id: "mariadb-10".into(),
            },
        }],
    };
    let selected = select_database_service(&services, ServiceType::MariaDB, &choices).unwrap();
    assert_eq!(selected.id, "mariadb-10");
}

#[test]
fn test_select_database_service_honors_install_choice() {
    let services = vec![
        installed_service("mariadb-10", "10", "10.11.2", 3306),
        installed_service("mariadb-11", "11", "11.4.2", 3307),
    ];
    let choices = OutdatedDatastoreChoices {
        datastores: vec![DatastoreSetup {
            service_type: ServiceType::MariaDB,
            action: DatastoreAction::Install { major: "11".into() },
        }],
    };
    let selected = select_database_service(&services, ServiceType::MariaDB, &choices).unwrap();
    assert_eq!(selected.id, "mariadb-11");
}
