//! GitHub API integration for team blob synchronization.

use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};
use crate::infrastructure::http::reqwest;

/// Parses a GitHub repository URL into owner and repo.
///
/// Accepts formats:
/// - `https://github.com/owner/repo`
/// - `https://github.com/owner/repo/`
pub fn parse_github_url(repo_url: &str) -> Result<(String, String)> {
    let url = repo_url
        .trim_end_matches('/')
        .strip_prefix("https://github.com/")
        .ok_or_else(|| {
            AppError::GitHubPushFailed(format!(
                "Invalid GitHub URL format: {} (expected https://github.com/owner/repo)",
                repo_url
            ))
        })?;

    let parts: Vec<&str> = url.split('/').collect();
    if parts.len() < 2 {
        return Err(AppError::GitHubPushFailed(format!(
            "Invalid GitHub URL format: {} (missing owner or repo)",
            repo_url
        )));
    }

    Ok((parts[0].to_string(), parts[1].to_string()))
}

/// Response from GitHub Contents API.
#[derive(Debug, Deserialize)]
struct GitHubContentResponse {
    sha: String,
}

/// Request body for GitHub Contents API PUT.
#[derive(Debug, Serialize)]
struct GitHubPutRequest<'a> {
    message: &'a str,
    content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    sha: Option<&'a str>,
}

/// Gets the current SHA of team.spin in the repository.
///
/// Returns `None` if the file doesn't exist yet.
pub async fn get_file_sha(owner: &str, repo: &str, token: &str) -> Result<Option<String>> {
    let url = format!(
        "https://api.github.com/repos/{}/{}/contents/team.spin",
        owner, repo
    );

    let client = reqwest::Client::new();
    let response = client
        .get(&url)
        .header("Authorization", format!("Bearer {}", token))
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "Spin-App")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .await
        .map_err(|e| AppError::GitHubPushFailed(format!("Failed to get file SHA: {}", e)))?;

    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(AppError::GitHubPushFailed(format!(
            "Failed to get file SHA: HTTP {} - {}",
            status, body
        )));
    }

    let content: GitHubContentResponse = response
        .json()
        .await
        .map_err(|e| AppError::GitHubPushFailed(format!("Failed to parse response: {}", e)))?;

    Ok(Some(content.sha))
}

/// Pushes team.spin to a GitHub repository.
///
/// Uses the GitHub Contents API: `PUT /repos/{owner}/{repo}/contents/team.spin`
pub async fn push_team_blob(
    owner: &str,
    repo: &str,
    token: &str,
    content: &str,
    sha: Option<&str>,
    message: &str,
) -> Result<()> {
    let url = format!(
        "https://api.github.com/repos/{}/{}/contents/team.spin",
        owner, repo
    );

    let body = GitHubPutRequest {
        message,
        content: BASE64.encode(content.as_bytes()),
        sha,
    };

    let client = reqwest::Client::new();
    let response = client
        .put(&url)
        .header("Authorization", format!("Bearer {}", token))
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "Spin-App")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .json(&body)
        .send()
        .await
        .map_err(|e| AppError::GitHubPushFailed(format!("Failed to push blob: {}", e)))?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(AppError::GitHubPushFailed(format!(
            "Failed to push blob: HTTP {} - {}",
            status, body
        )));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_github_url() {
        let (owner, repo) = parse_github_url("https://github.com/acme/team-config").unwrap();
        assert_eq!(owner, "acme");
        assert_eq!(repo, "team-config");

        let (owner, repo) = parse_github_url("https://github.com/acme/team-config/").unwrap();
        assert_eq!(owner, "acme");
        assert_eq!(repo, "team-config");
    }

    #[test]
    fn test_parse_github_url_invalid() {
        assert!(parse_github_url("https://gitlab.com/acme/repo").is_err());
        assert!(parse_github_url("https://github.com/acme").is_err());
        assert!(parse_github_url("not a url").is_err());
    }
}
