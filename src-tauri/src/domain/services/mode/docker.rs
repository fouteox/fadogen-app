//! Docker detection utilities.

use crate::infra::command::silent_async_cmd;

/// Checks if Docker CLI is installed.
pub async fn check_docker_installed() -> bool {
    silent_async_cmd("docker")
        .arg("--version")
        .output()
        .await
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Checks if Docker daemon is running.
pub async fn check_docker_running() -> bool {
    silent_async_cmd("docker")
        .arg("info")
        .output()
        .await
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Checks if Docker Compose V2 is available.
pub async fn check_compose_available() -> bool {
    silent_async_cmd("docker")
        .args(["compose", "version"])
        .output()
        .await
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_docker_detection_does_not_panic() {
        // These just verify the functions don't panic
        let _ = check_docker_installed().await;
        let _ = check_docker_running().await;
        let _ = check_compose_available().await;
    }
}
