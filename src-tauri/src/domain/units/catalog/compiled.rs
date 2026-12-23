use super::*;
use crate::domain::projects::server::ProjectServer;

pub fn compiled_image(server: ProjectServer) -> Option<PinnedImage> {
    match server {
        ProjectServer::LaravelRust => {
            Some(PinnedImage::new("docker.io/library/rust", "1.100.1-trixie"))
        }
        ProjectServer::LaravelGo => Some(PinnedImage::new(
            "docker.io/library/golang",
            "1.27.5-trixie",
        )),
        ProjectServer::Php | ProjectServer::Custom => None,
    }
}

fn application_role(server: ProjectServer) -> &'static str {
    match server {
        ProjectServer::LaravelRust => "rust",
        ProjectServer::LaravelGo => "go",
        ProjectServer::Php | ProjectServer::Custom => "php",
    }
}

pub fn compiled_container_name(slug: &str, server: ProjectServer) -> Option<String> {
    server.is_compiled().then(|| {
        format!(
            "{}-{}",
            project_pod_unit_name(slug),
            application_role(server)
        )
    })
}

/// Both toolchains run entirely in the pod. Dependencies and compiler
/// outputs live on a project-specific Linux volume, away from host builds.
pub(super) fn compiled_application(spec: &ProjectPodSpec) -> Option<(VolumeUnit, ContainerUnit)> {
    let role = application_role(spec.server);
    let (label, command, cache) = match spec.server {
        ProjectServer::LaravelRust => (
            "Laravel Rust",
            "cargo run -- serve",
            [
                EnvVar::new("CARGO_HOME", "/var/cache/fadogen/cargo"),
                EnvVar::new("CARGO_TARGET_DIR", "/var/cache/fadogen/target"),
            ],
        ),
        ProjectServer::LaravelGo => (
            "Laravel Go",
            "go run .",
            [
                EnvVar::new("GOPATH", "/var/cache/fadogen/go"),
                EnvVar::new("GOCACHE", "/var/cache/fadogen/build"),
            ],
        ),
        _ => return None,
    };
    let (volume, mut unit) = stateful_member(
        spec,
        role,
        label,
        BUILD_VOLUME_KEY,
        &spec.application_image,
        "/var/cache/fadogen",
    );
    let path = spec.path;
    unit.user = spec.host.php_user;
    // A bad checkout must not send the compiler into a restart loop.
    unit.restart = None;
    unit.exec = Some(command.into());
    unit.environment.extend(cache);
    unit.environment.extend([
        EnvVar::new("SERVER_HOST", "0.0.0.0"),
        EnvVar::new("SERVER_PORT", APPLICATION_HTTP_PORT.to_string()),
        EnvVar::new("APP_URL", format!("https://{}.dev.localhost", spec.slug)),
    ]);
    application_environment(spec, &mut unit, path);
    unit.working_dir = Some(path.into());
    Some((volume, unit))
}
