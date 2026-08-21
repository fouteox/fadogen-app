use crate::domain::projects::generation::env_editor::strip_env_value;
use std::path::Path;

type Result<T> = crate::domain::projects::error::Result<T>;

/// Secret-bearing keys whose generated values must never be committed into the
/// `.env.example` template (the project's `.env` carries fresh Reverb/AWS/app
/// secrets that `git add .` would otherwise publish).
const SECRET_ENV_KEYS: &[&str] = &[
    "APP_KEY",
    "REVERB_APP_ID",
    "REVERB_APP_KEY",
    "REVERB_APP_SECRET",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
];

/// Blanks every secret-bearing value, leaving non-secret keys untouched.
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
    fn strips_all_generated_secrets_not_just_app_key() {
        let env = "APP_KEY=base64:abc\n\
                   REVERB_APP_SECRET=supersecret\n\
                   AWS_SECRET_ACCESS_KEY=zzzkey\n\
                   DB_HOST=127.0.0.1\n";
        let out = strip_secret_values(env);

        // Secrets are blanked...
        assert!(out.contains("APP_KEY="));
        assert!(out.contains("REVERB_APP_SECRET="));
        assert!(!out.contains("supersecret"), "Reverb secret leaked: {out}");
        assert!(!out.contains("zzzkey"), "AWS secret leaked: {out}");
        // ...while non-secret values are preserved.
        assert!(out.contains("DB_HOST=127.0.0.1"));
    }
}
