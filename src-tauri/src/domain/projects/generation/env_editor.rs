use std::collections::HashSet;

/// Returns true for comments, blank lines, or lines without `=`.
fn is_non_assignment(line: &str) -> bool {
    line.starts_with('#') || !line.contains('=')
}

/// Replaces existing keys or appends new ones.
pub fn set_env_values(content: &str, values: &[(&str, &str)]) -> String {
    let mut replaced = HashSet::new();
    let mut lines: Vec<String> = content
        .lines()
        .map(|line| {
            if is_non_assignment(line) {
                return line.to_string();
            }
            let key = line.split('=').next().unwrap_or("");
            if let Some((_, new_value)) = values.iter().find(|(k, _)| *k == key) {
                replaced.insert(key.to_string());
                format!("{key}={new_value}")
            } else {
                line.to_string()
            }
        })
        .collect();

    // Append keys that were not found in existing content
    for (key, value) in values {
        if !replaced.contains(*key) {
            lines.push(format!("{key}={value}"));
        }
    }

    let mut result = lines.join("\n");
    // Preserve trailing newline if the original content had one
    if content.ends_with('\n') || !values.iter().all(|(k, _)| replaced.contains(*k)) {
        result.push('\n');
    }
    result
}

/// Removes the line with the given key entirely.
#[cfg(test)]
pub fn remove_env_key(content: &str, key: &str) -> String {
    let lines: Vec<&str> = content
        .lines()
        .filter(|line| {
            if is_non_assignment(line) {
                return true;
            }
            let line_key = line.split('=').next().unwrap_or("");
            line_key != key
        })
        .collect();

    let mut result = lines.join("\n");
    if content.ends_with('\n') {
        result.push('\n');
    }
    result
}

/// Keeps the key but empties the value (KEY=).
pub fn strip_env_value(content: &str, key: &str) -> String {
    let lines: Vec<String> = content
        .lines()
        .map(|line| {
            if is_non_assignment(line) {
                return line.to_string();
            }
            let line_key = line.split('=').next().unwrap_or("");
            if line_key == key {
                format!("{key}=")
            } else {
                line.to_string()
            }
        })
        .collect();

    let mut result = lines.join("\n");
    if content.ends_with('\n') {
        result.push('\n');
    }
    result
}

/// Replaces the values of keys the file already has, and only those,
/// keeping each value's own quoting: a key the project does not spell out
/// must not appear, and the doctrine-bundle recipe quotes `DATABASE_URL`.
pub fn set_existing_env_values(content: &str, values: &[(&str, &str)]) -> String {
    let lines: Vec<String> = content
        .lines()
        .map(|line| {
            if is_non_assignment(line) {
                return line.to_string();
            }
            let (key, old_value) = line.split_once('=').unwrap_or((line, ""));
            let Some((_, new_value)) = values.iter().find(|(k, _)| *k == key) else {
                return line.to_string();
            };
            let quote = ['"', '\''].into_iter().find(|q| {
                old_value.len() >= 2 && old_value.starts_with(*q) && old_value.ends_with(*q)
            });
            match quote {
                Some(quote) => format!("{key}={quote}{new_value}{quote}"),
                None => format!("{key}={new_value}"),
            }
        })
        .collect();

    let mut result = lines.join("\n");
    if content.ends_with('\n') {
        result.push('\n');
    }
    result
}

/// Read file, apply `set_env_values`, write back.
pub async fn update_env_file(
    path: &std::path::Path,
    values: &[(&str, &str)],
) -> std::io::Result<()> {
    let content = tokio::fs::read_to_string(path).await?;
    let updated = set_env_values(&content, values);
    tokio::fs::write(path, updated).await
}

/// Read file, apply `set_existing_env_values`, write back.
pub async fn update_existing_env_values(
    path: &std::path::Path,
    values: &[(&str, &str)],
) -> std::io::Result<()> {
    let content = tokio::fs::read_to_string(path).await?;
    let updated = set_existing_env_values(&content, values);
    tokio::fs::write(path, updated).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_set_env_values_replaces_existing() {
        let content = "APP_NAME=Laravel\nAPP_URL=http://localhost\n";
        let result = set_env_values(content, &[("APP_URL", "https://test.dev.localhost")]);
        assert!(result.contains("APP_URL=https://test.dev.localhost"));
        assert!(result.contains("APP_NAME=Laravel"));
    }

    #[test]
    fn test_set_env_values_appends_new() {
        let content = "APP_NAME=Laravel\n";
        let result = set_env_values(content, &[("NEW_KEY", "value")]);
        assert!(result.contains("APP_NAME=Laravel"));
        assert!(result.contains("NEW_KEY=value"));
    }

    #[test]
    fn test_set_env_values_handles_quoted() {
        let content = "APP_NAME=\"My App\"\n";
        let result = set_env_values(content, &[("APP_NAME", "\"New App\"")]);
        assert!(result.contains("APP_NAME=\"New App\""));
    }

    #[test]
    fn test_set_env_values_replaces_multiple() {
        let content = "APP_NAME=Laravel\nAPP_URL=http://localhost\nDB_HOST=127.0.0.1\n";
        let result = set_env_values(
            content,
            &[("APP_URL", "https://my.dev"), ("DB_HOST", "mysql")],
        );
        assert!(result.contains("APP_NAME=Laravel"));
        assert!(result.contains("APP_URL=https://my.dev"));
        assert!(result.contains("DB_HOST=mysql"));
    }

    #[test]
    fn test_strip_env_value() {
        let content = "APP_KEY=base64:abc123\nAPP_NAME=Laravel\n";
        let result = strip_env_value(content, "APP_KEY");
        assert!(result.contains("APP_KEY=\n") || result.contains("APP_KEY="));
        assert!(!result.contains("base64:abc123"));
        assert!(result.contains("APP_NAME=Laravel"));
    }

    #[test]
    fn test_remove_env_key() {
        let content = "APP_KEY=abc\nAPP_NAME=Laravel\n";
        let result = remove_env_key(content, "APP_KEY");
        assert!(!result.contains("APP_KEY"));
        assert!(result.contains("APP_NAME=Laravel"));
    }

    #[test]
    fn test_preserves_comments_and_blanks() {
        let content = "# Database\n\nDB_HOST=localhost\n";
        let result = set_env_values(content, &[("DB_HOST", "127.0.0.1")]);
        assert!(result.contains("# Database"));
        assert!(result.contains("DB_HOST=127.0.0.1"));
    }

    #[test]
    fn test_remove_preserves_comments() {
        let content = "# Secret\nAPP_KEY=abc\n# Name\nAPP_NAME=Laravel\n";
        let result = remove_env_key(content, "APP_KEY");
        assert!(result.contains("# Secret"));
        assert!(result.contains("# Name"));
        assert!(result.contains("APP_NAME=Laravel"));
        assert!(!result.contains("APP_KEY"));
    }

    #[test]
    fn test_strip_preserves_other_keys() {
        let content = "DB_CONNECTION=mysql\nDB_HOST=localhost\nDB_PORT=3306\n";
        let result = strip_env_value(content, "DB_HOST");
        assert!(result.contains("DB_CONNECTION=mysql"));
        assert!(result.contains("DB_HOST=\n") || result.contains("DB_HOST="));
        assert!(!result.contains("DB_HOST=localhost"));
        assert!(result.contains("DB_PORT=3306"));
    }

    #[test]
    fn test_set_env_values_empty_content() {
        let content = "";
        let result = set_env_values(content, &[("KEY", "value")]);
        assert!(result.contains("KEY=value"));
    }

    #[test]
    fn test_value_with_equals_sign() {
        let content = "APP_KEY=base64:abc=def==\n";
        let result = set_env_values(content, &[("APP_KEY", "base64:new=val==")]);
        assert!(result.contains("APP_KEY=base64:new=val=="));
    }
}
