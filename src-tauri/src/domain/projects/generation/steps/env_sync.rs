use crate::domain::projects::generation::env_editor::strip_env_value;
use std::path::Path;

type Result<T> = crate::domain::projects::error::Result<T>;

/// Secrets and machine-specific values excluded from the shared template.
///
/// The Reverb and Typesense credentials are neither: they are fixed, public
/// and shared by every project on the machine. They are blanked all the same,
/// so the template carries no credential at all and a developer cloning the
/// project takes every one of them from the service's own page.
const SECRET_ENV_KEYS: &[&str] = &[
    "APP_KEY",
    "REVERB_APP_ID",
    "REVERB_APP_KEY",
    "REVERB_APP_SECRET",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "TYPESENSE_API_KEY",
    "VITE_DEV_SERVER_KEY",
    "VITE_DEV_SERVER_CERT",
];

/// Blanks private values while preserving the rest of the environment.
fn strip_secret_values(content: &str) -> String {
    SECRET_ENV_KEYS
        .iter()
        .fold(content.to_string(), |acc, key| strip_env_value(&acc, key))
}

pub async fn sync_env_example(project_path: &Path) -> Result<()> {
    let env_path = project_path.join(".env");
    let example_path = project_path.join(".env.example");

    let content = tokio::fs::read_to_string(&env_path).await?;
    let stripped = strip_secret_values(&content);
    tokio::fs::write(&example_path, stripped).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vite_certificate_paths_do_not_travel_to_other_developers() {
        let out = strip_secret_values(
            "APP_URL=https://app.dev.localhost\nVITE_DEV_SERVER_KEY='/Users/dev/pki/server.key'\nVITE_DEV_SERVER_CERT='/Users/dev/pki/server.crt'\n",
        );
        assert!(!out.contains("/Users/dev/"));
        assert!(out.contains("APP_URL=https://app.dev.localhost"));
    }

    #[test]
    fn strips_all_generated_secrets_not_just_app_key() {
        let env = "APP_KEY=base64:abc\n\
                   REVERB_APP_SECRET=supersecret\n\
                   AWS_SECRET_ACCESS_KEY=zzzkey\n\
                   TYPESENSE_API_KEY=fadogen-typesense-key\n\
                   DB_HOST=127.0.0.1\n";
        let out = strip_secret_values(env);

        // Secrets are blanked...
        assert!(out.contains("APP_KEY="));
        assert!(out.contains("REVERB_APP_SECRET="));
        assert!(!out.contains("supersecret"), "Reverb secret leaked: {out}");
        assert!(!out.contains("zzzkey"), "AWS secret leaked: {out}");
        assert!(
            !out.contains("fadogen-typesense-key"),
            "Typesense key leaked: {out}"
        );
        // ...while non-secret values are preserved.
        assert!(out.contains("DB_HOST=127.0.0.1"));
    }
}
