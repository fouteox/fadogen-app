use crate::domain::projects::error::ProjectError;
use crate::domain::projects::generation::env_editor::update_env_file;
use std::path::Path;

type Result<T> = crate::domain::projects::error::Result<T>;

/// Serves Vite over HTTPS through the environment Laravel Vite reads, and
/// publishes it on `localhost`, preserving kit plugins.
///
/// The host has no environment variable of its own. Without it the plugin
/// publishes the host of `APP_URL`, which Safari sends to iCloud Private
/// Relay: the page opens and its scripts and styles do not load.
pub async fn configure_https(project_path: &Path, cert: &Path, key: &Path) -> Result<()> {
    let package = match tokio::fs::read(project_path.join("package.json")).await {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let package: serde_json::Value = serde_json::from_slice(&package)
        .map_err(|error| generation_error(format!("Cannot read package.json: {error}")))?;
    let uses_laravel_vite = ["dependencies", "devDependencies"].iter().any(|section| {
        package
            .get(section)
            .and_then(|deps| deps.get("laravel-vite-plugin"))
            .is_some()
    });
    if !uses_laravel_vite {
        return Ok(());
    }
    update_env_file(
        &project_path.join(".env"),
        &[
            ("VITE_DEV_SERVER_CERT", &dotenv_path(cert)?),
            ("VITE_DEV_SERVER_KEY", &dotenv_path(key)?),
        ],
    )
    .await?;
    for name in ["vite.config.ts", "vite.config.js"] {
        let path = project_path.join(name);
        let config = match tokio::fs::read_to_string(&path).await {
            Ok(config) => config,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        match publish_on_localhost(&config) {
            Some(config) => tokio::fs::write(&path, config).await?,
            None => log::info!("[Projects] {name} keeps the Vite host it has"),
        }
    }
    Ok(())
}

/// The configuration with `server.hmr.host` set to `localhost`, the option
/// Laravel Vite reads first when it publishes its URL. `None` when the
/// configuration already sets `hmr`, or has no object to add it to.
fn publish_on_localhost(config: &str) -> Option<String> {
    const HMR: &str = "hmr: { host: 'localhost' },";
    if config.contains("hmr") {
        return None;
    }
    let newline = if config.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let insert_after = |opening: &str, added: &str| {
        let at = config.find(opening)? + opening.len();
        Some(format!("{}{added}{}", &config[..at], &config[at..]))
    };
    insert_after(
        &format!("{newline}    server: {{{newline}"),
        &format!("        {HMR}{newline}"),
    )
    .or_else(|| {
        insert_after(
            &format!("defineConfig({{{newline}"),
            &format!("    server: {{{newline}        {HMR}{newline}    }},{newline}"),
        )
    })
}

fn generation_error(detail: String) -> ProjectError {
    ProjectError::GenerationFailed {
        step: "configuring-environment".into(),
        detail,
    }
}

fn dotenv_path(path: &Path) -> Result<String> {
    let value = path
        .to_str()
        .ok_or_else(|| generation_error("Vite certificate path must be UTF-8".into()))?;
    if value.chars().any(char::is_control) {
        return Err(generation_error(
            "Vite certificate path contains a control character".into(),
        ));
    }
    // Dotenv strips the matching delimiter; dotenv-expand consumes escaped dollars.
    // Choosing an absent delimiter avoids relying on incompatible quote escaping.
    let quote = ['\'', '"']
        .into_iter()
        .find(|quote| !value.contains(*quote))
        .ok_or_else(|| {
            generation_error("Vite certificate path contains both dotenv quote delimiters".into())
        })?;
    Ok(format!("{quote}{}{quote}", value.replace('$', "\\$")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires FADOGEN_LARAVEL_VITE_PLUGIN pointing to an installed plugin entry point"]
    async fn installed_laravel_vite_consumes_generated_https_configuration() {
        let plugin = std::env::var("FADOGEN_LARAVEL_VITE_PLUGIN").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let pki = dir.path().join("Application Support").join("cost $5");
        tokio::fs::create_dir_all(&pki).await.unwrap();
        let cert = pki.join("server.crt");
        let key = pki.join("server.key");
        tokio::fs::write(&cert, "fixture certificate")
            .await
            .unwrap();
        tokio::fs::write(&key, "fixture key").await.unwrap();
        tokio::fs::write(
            dir.path().join("package.json"),
            r#"{"devDependencies":{"laravel-vite-plugin":"*"}}"#,
        )
        .await
        .unwrap();
        tokio::fs::write(
            dir.path().join(".env"),
            "APP_URL=https://myapp-2.dev.localhost\n",
        )
        .await
        .unwrap();
        configure_https(dir.path(), &cert, &key).await.unwrap();
        let script = r#"
            const assert = (await import('node:assert')).strict;
            const { pathToFileURL } = await import('node:url');
            const { default: laravel } = await import(pathToFileURL(process.argv[1]));
            for (const entry of ['app.tsx', 'app.ts', 'app.js']) {
                const plugin = laravel({ input: ['resources/css/app.css', `resources/js/${entry}`], refresh: true })[0];
                const config = await plugin.config({ server: { hmr: { host: 'localhost' } } }, { command: 'serve', mode: 'development' });
                assert.equal(config.server.host, 'myapp-2.dev.localhost');
                assert.equal(config.server.hmr.host, 'localhost');
                assert.equal(config.server.https.cert.toString(), 'fixture certificate');
                assert.equal(config.server.https.key.toString(), 'fixture key');
                assert.ok(config.server.cors.origin.includes('https://myapp-2.dev.localhost'));
            }
            const fs = await import('node:fs');
            fs.rmSync('Application Support', { recursive: true });
            await laravel({ input: 'resources/js/app.js' })[0].config({}, { command: 'build', mode: 'production' });
        "#;
        let output = std::process::Command::new("node")
            .args(["--input-type=module", "--eval", script, &plugin])
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[tokio::test]
    async fn vite_https_uses_the_shared_certificate_and_publishes_localhost() {
        let dir = tempfile::tempdir().unwrap();
        let env = dir.path().join(".env");
        let config = dir.path().join("vite.config.ts");
        let original_config = "export default defineConfig({\n    plugins: [laravel({ refresh: true }), react()],\n    server: {\n        watch: {},\n    },\n});\n";
        tokio::fs::write(
            &env,
            "APP_URL=https://myapp-2.dev.localhost\nAPP_KEY=keep-me\n",
        )
        .await
        .unwrap();
        tokio::fs::write(&config, original_config).await.unwrap();
        tokio::fs::write(
            dir.path().join("package.json"),
            r#"{"devDependencies":{"laravel-vite-plugin":"^3.2.0"}}"#,
        )
        .await
        .unwrap();
        let cert =
            Path::new("/Users/dev/Library/Application Support/app.fadogen.dev/pki/server.crt");
        let key =
            Path::new("/Users/dev/Library/Application Support/app.fadogen.dev/pki/server.key");
        configure_https(dir.path(), cert, key).await.unwrap();
        let first = tokio::fs::read_to_string(&env).await.unwrap();
        assert!(first.contains("VITE_DEV_SERVER_CERT='"));
        assert!(first.contains("VITE_DEV_SERVER_KEY='"));
        assert!(first.contains(&cert.display().to_string()));
        assert!(first.contains("APP_URL=https://myapp-2.dev.localhost"));
        assert!(first.contains("APP_KEY=keep-me"));
        configure_https(dir.path(), cert, key).await.unwrap();
        assert_eq!(tokio::fs::read_to_string(&env).await.unwrap(), first);
        assert_eq!(
            tokio::fs::read_to_string(config).await.unwrap(),
            original_config.replace(
                "    server: {\n",
                "    server: {\n        hmr: { host: 'localhost' },\n"
            )
        );
    }

    #[test]
    fn localhost_is_published_whatever_the_shape_of_the_configuration() {
        // The Livewire starter, in JavaScript, with its own server options.
        assert_eq!(
            publish_on_localhost("defineConfig({\r\n    server: {\r\n        cors: true,\r\n"),
            Some(
                "defineConfig({\r\n    server: {\r\n        hmr: { host: 'localhost' },\r\n        cors: true,\r\n"
                    .into()
            )
        );
        // A kit that configures no server.
        assert_eq!(
            publish_on_localhost("export default defineConfig({\n    plugins: [],\n});\n"),
            Some(
                "export default defineConfig({\n    server: {\n        hmr: { host: 'localhost' },\n    },\n    plugins: [],\n});\n"
                    .into()
            )
        );
        // A choice the kit already made, or a shape this does not know.
        for config in [
            "defineConfig({\n    server: {\n        hmr: { host: 'example.test' },\n",
            "export default config;\n",
        ] {
            assert_eq!(publish_on_localhost(config), None, "{config}");
        }
    }

    #[tokio::test]
    async fn vite_https_leaves_a_custom_non_laravel_toolchain_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let env = dir.path().join(".env");
        tokio::fs::write(&env, "APP_KEY=keep-me\n").await.unwrap();
        tokio::fs::write(
            dir.path().join("package.json"),
            r#"{"devDependencies":{"vite":"^8.0.0"}}"#,
        )
        .await
        .unwrap();
        configure_https(dir.path(), Path::new("server.crt"), Path::new("server.key"))
            .await
            .unwrap();
        assert_eq!(
            tokio::fs::read_to_string(env).await.unwrap(),
            "APP_KEY=keep-me\n"
        );
    }
}
