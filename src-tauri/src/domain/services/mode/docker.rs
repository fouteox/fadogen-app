//! Docker detection utilities.

use crate::infrastructure::command::silent_cmd;

/// Checks if Docker CLI is installed.
pub fn check_docker_installed() -> bool {
    silent_cmd("docker")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Checks if Docker daemon is running.
pub fn check_docker_running() -> bool {
    silent_cmd("docker")
        .arg("info")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Checks if Docker Compose V2 is available.
pub fn check_compose_available() -> bool {
    silent_cmd("docker")
        .args(["compose", "version"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_docker_detection_does_not_panic() {
        // These just verify the functions don't panic
        let _ = check_docker_installed();
        let _ = check_docker_running();
        let _ = check_compose_available();
    }
}
