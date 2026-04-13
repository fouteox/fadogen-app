use crate::domain::projects::generation::env_editor::strip_env_value;
use std::path::Path;

type Result<T> = crate::domain::projects::error::Result<T>;

pub async fn sync_env_example(project_path: &Path) -> Result<()> {
    let env_path = project_path.join(".env");
    let example_path = project_path.join(".env.example");

    let content = tokio::fs::read_to_string(&env_path).await?;
    let stripped = strip_env_value(&content, "APP_KEY");
    tokio::fs::write(&example_path, stripped).await?;
    Ok(())
}
