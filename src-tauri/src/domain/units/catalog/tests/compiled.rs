use super::*;
use crate::domain::projects::server::ProjectServer;
#[test]
fn laravel_go_uses_the_embedded_connection_instead_of_a_named_postgres_entry() {
    let database = ProjectDatabase {
        engine: DatabaseEngine::PostgreSql,
        image: database_image(DatabaseEngine::PostgreSql, "19").unwrap(),
        port: 5432,
        username: "postgres".into(),
        url_scheme: Some("postgres".into()),
        foreign_url: false,
        ..mariadb()
    };
    let spec = ProjectPodSpec {
        server: ProjectServer::LaravelGo,
        application_image: compiled_image(ProjectServer::LaravelGo).unwrap(),
        database: Some(&database),
        ..linux_spec()
    };
    let (_, app) = compiled_application(&spec).unwrap();
    let rendered = app.render();
    assert!(
        rendered.contains("Environment=DATABASE_URL=postgres://postgres@127.0.0.1:5432/myapp\n")
    );
    assert!(!rendered.contains("Environment=DB_CONNECTION="));
}

#[test]
fn compiled_laravel_keeps_the_workdir_and_cache_in_the_pod() {
    for runtime in [ProjectServer::LaravelRust, ProjectServer::LaravelGo] {
        let mut spec = spec();
        spec.server = runtime;
        spec.application_image = compiled_image(runtime).unwrap();
        spec.path = "/mnt/d/My Apps/shop $1 50%";
        let current = project_units(&spec);
        let stale = project_stale_member_units(&spec);
        assert!(
            current
                .iter()
                .all(|unit| !stale.iter().any(|old| old.file_name() == unit.file_name()))
        );
        assert!(
            stale
                .iter()
                .any(|unit| unit.file_name() == "fadogen-myapp-php.container")
        );
        assert!(
            current
                .iter()
                .all(|unit| file_belongs_to_project(spec.slug, &unit.file_name()))
        );
        let (volume, app) = compiled_application(&spec).unwrap();
        assert_eq!(
            volume.file_name(),
            "fadogen-myapp-a1b2c3d4-build-data.volume"
        );
        assert!(
            app.render()
                .contains("WorkingDir=/mnt/d/My Apps/shop $$1 50%%\n")
        );
        assert!(
            app.render()
                .contains("Volume=fadogen-myapp-a1b2c3d4-build-data.volume:/var/cache/fadogen")
        );
        assert_eq!(app.volumes[1].target, "/mnt/d/My Apps/shop $1 50%");
        assert!(app.ports.is_empty());
        assert!(app.networks.is_empty());
        assert!(app.secrets.is_empty());
        assert!(
            app.environment
                .iter()
                .any(|env| matches!(env.key.as_str(), "GOCACHE" | "CARGO_TARGET_DIR"))
        );
    }
}
