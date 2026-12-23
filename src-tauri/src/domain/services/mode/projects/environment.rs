use super::*;

pub(super) fn project_services(project: &Project) -> Result<env_services::DerivedServices> {
    let path = Path::new(&project.path);
    if !project.server.is_compiled() {
        return derive_services_from_env(path, &project.name);
    }
    let text = match std::fs::read_to_string(path.join(".env")) {
        Ok(contents) => contents,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            compiled_template(path)?.unwrap_or_default()
        }
        Err(e) => return Err(e.into()),
    };
    Ok(env_services::derive_compiled_services(&text))
}

fn compiled_template(root: &Path) -> Result<Option<String>> {
    let path = root.join(".env.example");
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() => Ok(Some(std::fs::read_to_string(path)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
        Ok(_) => Err(ServiceError::InvalidInput(
            ".env.example must be a regular file".into(),
        )),
    }
}

/// Only the explicit first start can seed the environment. Never replace
/// a developer's file, even one created while images were being pulled.
pub(in crate::domain::services::mode) fn seed_compiled_env(pod: &ProjectPod) -> Result<bool> {
    use crate::domain::projects::generation::env_editor::set_env_values;
    use base64::Engine;
    use std::io::Write;
    if !pod.server.is_compiled() {
        return Ok(false);
    }
    let target = pod.path.join(".env");
    match target.symlink_metadata() {
        Ok(_) => return Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let Some(template) = compiled_template(&pod.path)? else {
        return Ok(false);
    };
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|e| ServiceError::InitFailed(e.to_string()))?;
    let key = format!(
        "base64:{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    );
    let url = format!("https://{}.dev.localhost", pod.slug);
    let contents = set_env_values(&template, &[("APP_KEY", &key), ("APP_URL", &url)]);
    let mut file = tempfile::NamedTempFile::new_in(&pod.path)?;
    file.write_all(contents.as_bytes())?;
    match file.persist_noclobber(target) {
        Ok(_) => Ok(true),
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(true),
        Err(e) => Err(e.error.into()),
    }
}

/// Keep the host path for the probe and resolve both engine paths once.
pub(super) fn named_tree(
    platform: Platform,
    project_path: &Path,
) -> Result<(PathBuf, ProjectMount)> {
    let mount = ProjectMount::resolve(platform, project_path, &resolve_webroot(project_path))?;
    Ok((project_path.to_path_buf(), mount))
}

/// The image's classic-mode root follows the host layout at each gesture.
/// Keep the same absolute path inside the project bind mount (ADR 0014).
fn resolve_webroot(project_path: &Path) -> PathBuf {
    let public = project_path.join("public");
    if public.is_dir() {
        public
    } else {
        project_path.to_path_buf()
    }
}

/// Reads the project's dotenv cascade and derives its stateful services
/// (issue #48). Symfony's `loadEnv` order: `.env`, `.env.local` (skipped
/// when `APP_ENV` is `test`), `.env.<env>`, `.env.<env>.local`, later files
/// overriding, which the last-wins parsing reproduces by concatenation,
/// `APP_ENV` re-read after `.env.local` exactly like `loadEnv`. A Laravel
/// project simply has none of the override files. A missing file
/// contributes nothing; any other read failure surfaces, a silently
/// dropped member would deposit a pod whose app has no database.
pub(super) fn derive_services_from_env(
    path: &Path,
    name: &str,
) -> Result<env_services::DerivedServices> {
    let read_optional = |file_name: &str| -> Result<Option<String>> {
        let file = path.join(file_name);
        match std::fs::read_to_string(&file) {
            Ok(content) => Ok(Some(content)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(ServiceError::InitFailed(format!(
                "unreadable {file_name} of project {name} at {}: {e}",
                file.display()
            ))),
        }
    };
    let base = read_optional(".env")?;
    // The cascade is Symfony's loader semantics: Laravel loads .env alone,
    // and an .env.local left by another tool must not override it.
    if !is_symfony_project(path) {
        return Ok(env_services::derive_services(
            &base.unwrap_or_default(),
            env_services::Dialect::Laravel,
        ));
    }
    // loadEnv loads .env.dist as the base when .env does not exist.
    let mut text = match base {
        Some(text) => text,
        None => read_optional(".env.dist")?.unwrap_or_default(),
    };
    let app_env = |text: &str| {
        env_services::lookup(text, "APP_ENV", env_services::Dialect::Symfony)
            .unwrap_or_else(|| "dev".to_string())
    };
    if app_env(&text) != "test"
        && let Some(local) = read_optional(".env.local")?
    {
        text.push('\n');
        text.push_str(&local);
    }
    // Re-read after .env.local, exactly like loadEnv ($env is re-taken from
    // the populated environment there), and `local` names no suffix files.
    let env = app_env(&text);
    // The environment names a file: only a path-safe name may reach the
    // filesystem (APP_ENV is project data).
    if !env.is_empty()
        && env != "local"
        && env
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        for file_name in [format!(".env.{env}"), format!(".env.{env}.local")] {
            if let Some(extra) = read_optional(&file_name)? {
                text.push('\n');
                text.push_str(&extra);
            }
        }
    }
    Ok(env_services::derive_services(
        &text,
        env_services::Dialect::Symfony,
    ))
}

/// Whether the project is a Symfony application: its composer.json requires
/// symfony/framework-bundle or symfony/runtime. Best-effort, an unreadable
/// or unparsable composer.json reads as not Symfony.
fn is_symfony_project(path: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(path.join("composer.json")) else {
        return false;
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    crate::domain::services::mode::path_caches::declares_symfony(&json)
}
