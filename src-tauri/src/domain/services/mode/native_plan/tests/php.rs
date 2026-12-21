use super::*;

/// PHP lines as binaries.fadogen.app lists them: 8.1 still listed past
/// its end of life, and no 9.0, a line the images could serve before
/// any native build of it is published.
fn php_metadata() -> HashMap<String, PhpVersionMeta> {
    [
        ("8.1", true),
        ("8.3", false),
        ("8.4", false),
        ("8.5", false),
    ]
    .into_iter()
    .map(|(version, is_eol)| {
        (
            version.to_string(),
            PhpVersionMeta {
                latest: format!("{version}.0"),
                filename: format!("php-{version}.tar.gz"),
                sha256: "sha".to_string(),
                is_eol,
            },
        )
    })
    .collect()
}

fn plan_with_php(php: PhpLine<'_>) -> NativeSwitchPlan {
    let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
    let installed = [service(ServiceType::MariaDB, "12", 3306)];
    build_plan(&NativePlanInputs {
        installed: &installed,
        deposited_database: Some((DatabaseEngine::MariaDb, "12".to_string())),
        php,
        ..inputs(&derived, &macos_metadata())
    })
}

#[test]
fn the_default_php_version_or_an_installed_one_needs_nothing() {
    // The default marker follows the default native version, which is
    // installed by definition: nothing is asked of the installed list.
    assert!(PhpLine::is_installed(VERSION_DEFAULT, |_| unreachable!()));
    assert!(PhpLine::is_installed("8.4", |version| version == "8.4"));
    assert!(!PhpLine::is_installed("8.6", |version| version == "8.4"));

    let plan = plan_with_php(PhpLine::Installed);
    assert!(plan.is_empty());
    assert!(plan.require_consent(false).is_ok());
}

#[test]
fn a_php_version_the_platform_serves_is_installed_with_the_plan() {
    // A project born in its pod on a version never installed natively:
    // its PHP-FPM is what it renders to once back, so the plan installs
    // it, under the same validation as the services.
    let metadata = php_metadata();
    let php = PhpLine::missing("8.5", &metadata);
    assert_eq!(php, PhpLine::Served("8.5"));

    let plan = plan_with_php(php);
    assert_eq!(plan.php_install.as_deref(), Some("8.5"));
    assert_eq!(plan.blocked, None);
    assert!(!plan.is_empty());
    assert!(matches!(
        plan.require_consent(false),
        Err(ServiceError::NativePlanNotAccepted)
    ));
    assert!(plan.require_consent(true).is_ok());
}

#[test]
fn a_php_version_the_platform_serves_no_build_of_blocks_the_way_back() {
    // Nothing could serve the project natively: the switch is refused
    // whatever the developer validated, before anything moves.
    let metadata = php_metadata();
    let php = PhpLine::missing("9.0", &metadata);
    assert_eq!(php, PhpLine::Unserved("9.0"));

    let plan = plan_with_php(php);
    assert_eq!(plan.php_install, None);
    assert_eq!(
        plan.blocked,
        Some(NativePlanBlock::PhpUnavailable {
            version: "9.0".to_string()
        })
    );
    assert!(!plan.is_empty());
    assert!(matches!(
        plan.require_consent(true),
        Err(ServiceError::PhpUnavailableNatively { version }) if version == "9.0"
    ));
}

#[test]
fn a_php_version_past_its_end_of_life_blocks_the_way_back_for_good() {
    // A line still listed past its end of life is one the install
    // refuses, and no build will come: the refusal says so, rather than
    // telling the developer to wait for one.
    let metadata = php_metadata();
    let php = PhpLine::missing("8.1", &metadata);
    assert_eq!(php, PhpLine::EndOfLife("8.1"));

    let plan = plan_with_php(php);
    assert_eq!(plan.php_install, None);
    assert_eq!(
        plan.blocked,
        Some(NativePlanBlock::PhpEndOfLife {
            version: "8.1".to_string()
        })
    );
    assert!(matches!(
        plan.require_consent(true),
        Err(ServiceError::PhpEndOfLifeNatively { version }) if version == "8.1"
    ));
}
