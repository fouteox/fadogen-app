use crate::domain::projects::error::ProjectError;
use std::path::Path;

type Result<T> = crate::domain::projects::error::Result<T>;

const TRUST_PROXIES: &str = "$middleware->trustProxies(at: '*');";
const USE_STATEMENT: &str = "use Illuminate\\Foundation\\Configuration\\Middleware;";

/// Injects trusted proxy middleware into bootstrap/app.php.
pub async fn configure_trusted_proxies(project_path: &Path) -> Result<()> {
    let file_path = project_path.join("bootstrap").join("app.php");
    let content = tokio::fs::read_to_string(&file_path).await.map_err(|e| {
        ProjectError::GenerationFailed {
            step: "proxies".into(),
            detail: format!("Cannot read bootstrap/app.php: {e}"),
        }
    })?;

    let updated = inject_trusted_proxies(&content);

    tokio::fs::write(&file_path, updated)
        .await
        .map_err(|e| ProjectError::GenerationFailed {
            step: "proxies".into(),
            detail: format!("Cannot write bootstrap/app.php: {e}"),
        })?;

    Ok(())
}

/// The Symfony trusted-proxy configuration, as its own packages file so the
/// recipe-owned `framework.yaml` is never edited. Every
/// `config/packages/*.yaml` is loaded by the MicroKernel, and the
/// `framework` extension exists on the bare skeleton too. `private_ranges`
/// covers the pod loopback and gateway the Container Caddy proxies through
/// (Symfony has no Laravel-style `*`); in Native mode Caddy serves PHP over
/// FastCGI without forwarded headers, so the setting stays inert.
const SYMFONY_TRUSTED_PROXIES_YAML: &str = "\
framework:
    trusted_proxies: 'private_ranges'
    trusted_headers: ['x-forwarded-for', 'x-forwarded-host', 'x-forwarded-proto', 'x-forwarded-port', 'x-forwarded-prefix']
";

/// Writes the Symfony trusted-proxy packages file. An existing file (a
/// future recipe could own one) is left untouched, like the Laravel
/// injection skips an existing `trustProxies` call.
pub async fn configure_symfony_trusted_proxies(project_path: &Path) -> Result<()> {
    let file_path = project_path
        .join("config")
        .join("packages")
        .join("trusted_proxies.yaml");
    if file_path.exists() {
        return Ok(());
    }
    tokio::fs::write(&file_path, SYMFONY_TRUSTED_PROXIES_YAML)
        .await
        .map_err(|e| ProjectError::GenerationFailed {
            step: "proxies".into(),
            detail: format!("Cannot write config/packages/trusted_proxies.yaml: {e}"),
        })?;
    Ok(())
}

/// Pure function: injects trusted proxy config into the bootstrap/app.php content.
pub fn inject_trusted_proxies(content: &str) -> String {
    if content.contains("trustProxies") {
        return content.to_string();
    }

    // Case 1: ->withMiddleware(...) { ... } block exists — inject inside it
    if let Some(pos) = content.find("->withMiddleware(")
        && let Some(brace_pos) = content[pos..].find('{')
    {
        let insert_at = pos + brace_pos + 1;
        let mut result = String::with_capacity(content.len() + 100);
        result.push_str(&content[..insert_at]);
        result.push_str("\n        ");
        result.push_str(TRUST_PROXIES);
        result.push_str(&content[insert_at..]);
        return result;
    }

    // Case 2: No withMiddleware -- add the block before ->withExceptions or ->create()
    let mut result = content.to_string();

    // Ensure the use statement is present
    if !result.contains(USE_STATEMENT)
        && let Some(last_use) = result.rfind("use ")
        && let Some(semicolon) = result[last_use..].find(';')
    {
        let insert_at = last_use + semicolon + 1;
        result.insert_str(insert_at, &format!("\n{USE_STATEMENT}"));
    }

    let middleware_block = format!(
        "\n    ->withMiddleware(function (Middleware $middleware) {{\n        {TRUST_PROXIES}\n    }})"
    );

    if let Some(pos) = result.find("->withExceptions") {
        result.insert_str(pos, &middleware_block);
    } else if let Some(pos) = result.find("->create()") {
        result.insert_str(pos, &middleware_block);
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_inject_trusted_proxies_existing_middleware() {
        let content = r#"return Application::configure(basePath: dirname(__DIR__))
    ->withRouting(
        web: __DIR__.'/../routes/web.php',
    )
    ->withMiddleware(function (Middleware $middleware) {
        //
    })
    ->withExceptions(function (Exceptions $exceptions) {
        //
    })->create();"#;

        let result = inject_trusted_proxies(content);
        assert!(result.contains(TRUST_PROXIES));
        assert!(result.contains("->withMiddleware("));
    }

    #[test]
    fn test_inject_trusted_proxies_no_middleware() {
        let content = r#"use Illuminate\Foundation\Application;
use Illuminate\Foundation\Configuration\Exceptions;

return Application::configure(basePath: dirname(__DIR__))
    ->withRouting(
        web: __DIR__.'/../routes/web.php',
    )
    ->withExceptions(function (Exceptions $exceptions) {
        //
    })->create();"#;

        let result = inject_trusted_proxies(content);
        assert!(result.contains(TRUST_PROXIES));
        assert!(result.contains("->withMiddleware("));
    }

    #[test]
    fn test_inject_trusted_proxies_already_present() {
        let content = "trustProxies(at: '*')";
        let result = inject_trusted_proxies(content);
        assert_eq!(result, content);
    }

    #[tokio::test]
    async fn symfony_trusted_proxies_file_is_written_once() {
        let dir = tempfile::tempdir().unwrap();
        let packages = dir.path().join("config").join("packages");
        std::fs::create_dir_all(&packages).unwrap();

        configure_symfony_trusted_proxies(dir.path()).await.unwrap();
        let file = packages.join("trusted_proxies.yaml");
        let written = std::fs::read_to_string(&file).unwrap();
        // The forwarded scheme is the point: without it, HTTPS behind the
        // Container reverse proxy reads as HTTP.
        assert!(written.contains("trusted_proxies: 'private_ranges'"));
        assert!(written.contains("x-forwarded-proto"));

        // An existing file (a future recipe could own one) is preserved.
        std::fs::write(&file, "framework:\n    trusted_proxies: 'REMOTE_ADDR'\n").unwrap();
        configure_symfony_trusted_proxies(dir.path()).await.unwrap();
        let kept = std::fs::read_to_string(&file).unwrap();
        assert!(kept.contains("REMOTE_ADDR"));
    }
}
