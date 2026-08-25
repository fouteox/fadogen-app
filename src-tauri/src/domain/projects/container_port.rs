//! Per-project published container port allocation (ADR 0014).
//!
//! In container mode each project's pod publishes its web tier on a high
//! loopback port. The port is allocated on the project's first switch to
//! container mode, persisted in the database, and reused for life so the pod
//! never has to be recreated for a port change.

use std::ops::RangeInclusive;

use crate::domain::projects::error::{ProjectError, Result};
use crate::domain::projects::repository::SqliteProjectRepository;
use crate::domain::services::core::port_check;

/// Inclusive high-port range scanned when allocating a project's published
/// port. High enough to stay clear of the fixed service ports and of common
/// development servers.
pub const CONTAINER_PORT_RANGE: RangeInclusive<u16> = 20000..=29999;

/// Returns the project's published container port, allocating and persisting
/// one on first call (ADR 0014). An already-allocated port is returned as-is,
/// without any availability probe: it is reused for life and never reallocated.
// Slice 2 of the vertical skeleton (#42): the production caller is the
// container-mode project start that consumes the port in the project pod's
// Quadlet; until it lands only the tests exercise this entry point.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the container-mode project start (#47) consumes the port"
    )
)]
pub async fn ensure_container_port(
    repo: &SqliteProjectRepository,
    project_id: &str,
) -> Result<u16> {
    ensure_container_port_in(repo, project_id, CONTAINER_PORT_RANGE).await
}

/// Range-parametrized core of [`ensure_container_port`], so tests can pin the
/// scan to ports they control.
async fn ensure_container_port_in(
    repo: &SqliteProjectRepository,
    project_id: &str,
    range: RangeInclusive<u16>,
) -> Result<u16> {
    let project = repo.get_by_id(project_id).await?;
    if let Some(port) = project.container_port {
        return Ok(port);
    }

    let (start, end) = (*range.start(), *range.end());
    for port in range {
        // gvproxy publishes on the host loopback, so availability is probed
        // there.
        if !port_check::is_port_bindable(port) {
            continue;
        }
        // The claim is atomic: it both checks uniqueness and persists in one
        // statement. A port owned by another project is refused even when
        // nothing currently listens on it (its pod may simply be stopped),
        // and a concurrent allocator losing the race moves on to the next
        // candidate.
        if repo.try_claim_container_port(project_id, port).await? {
            return Ok(port);
        }
        // The claim also loses when a concurrent allocation for this same
        // project won in the meantime; that claim is final (ADR 0014), so
        // return it instead of scanning further.
        if let Some(existing) = repo.get_by_id(project_id).await?.container_port {
            return Ok(existing);
        }
    }

    Err(ProjectError::NoFreePort { start, end })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::projects::model::{CreateProjectRequest, Project, VERSION_DEFAULT};
    use sqlx::sqlite::SqlitePoolOptions;
    use std::net::{Ipv4Addr, SocketAddrV4, TcpListener};

    /// Spins up a fresh on-disk SQLite database with all migrations applied,
    /// returning the temp dir (kept alive so the db file survives) and the
    /// project repository.
    async fn setup() -> (tempfile::TempDir, SqliteProjectRepository) {
        let dir = tempfile::tempdir().expect("temp dir");
        let db_path = dir.path().join("spin-test.sqlite");
        let url = format!("sqlite:{}?mode=rwc", db_path.display());
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect(&url)
            .await
            .expect("connect temp sqlite");
        sqlx::migrate!().run(&pool).await.expect("run migrations");
        (dir, SqliteProjectRepository::new(pool))
    }

    async fn create_project(repo: &SqliteProjectRepository, name: &str) -> Project {
        repo.create(
            CreateProjectRequest {
                name: name.to_string(),
                path: format!("/projects/{name}"),
                watched_directory_id: None,
            },
            &format!("https://{name}.dev.localhost"),
            VERSION_DEFAULT,
        )
        .await
        .expect("create project")
    }

    /// Finds `count` consecutive loopback-bindable ports starting the scan at
    /// `from`, so each test drives the allocator over ports it knows are free.
    /// Tests run in parallel, so each one scans from its own base to keep them
    /// from racing for the same ports.
    fn find_free_ports(from: u16, count: u16) -> u16 {
        let mut start = from;
        loop {
            let all_free = (start..start + count)
                .all(|p| TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, p)).is_ok());
            if all_free {
                return start;
            }
            start += 1;
        }
    }

    #[tokio::test]
    async fn allocates_persists_and_returns_same_port_on_next_call() {
        let (_dir, repo) = setup().await;
        let project = create_project(&repo, "myapp").await;
        let start = find_free_ports(21000, 1);
        let range = start..=start;

        let port = ensure_container_port_in(&repo, &project.id, range.clone())
            .await
            .expect("allocate");
        assert_eq!(port, start);

        // Persisted: visible through the repository.
        let fetched = repo.get_by_id(&project.id).await.expect("get by id");
        assert_eq!(fetched.container_port, Some(port));

        // Idempotent: the second call returns the persisted port.
        let again = ensure_container_port_in(&repo, &project.id, range)
            .await
            .expect("second call");
        assert_eq!(again, port);
    }

    #[tokio::test]
    async fn skips_port_occupied_on_loopback() {
        let (_dir, repo) = setup().await;
        let project = create_project(&repo, "myapp").await;
        let start = find_free_ports(21100, 2);

        // Occupy the first candidate on the loopback, as gvproxy would.
        let _listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, start))
            .expect("occupy first candidate");

        let port = ensure_container_port_in(&repo, &project.id, start..=start + 1)
            .await
            .expect("allocate");
        assert_eq!(port, start + 1);
    }

    #[tokio::test]
    async fn skips_port_allocated_to_another_project() {
        let (_dir, repo) = setup().await;
        let owner = create_project(&repo, "owner").await;
        let newcomer = create_project(&repo, "newcomer").await;
        let start = find_free_ports(21200, 2);

        // The first candidate belongs to another project. Nothing listens on
        // it (its pod is stopped), so only the database can reveal the claim.
        assert!(
            repo.try_claim_container_port(&owner.id, start)
                .await
                .expect("claim first candidate")
        );

        let port = ensure_container_port_in(&repo, &newcomer.id, start..=start + 1)
            .await
            .expect("allocate");
        assert_eq!(port, start + 1);
    }

    #[tokio::test]
    async fn errors_when_range_is_exhausted() {
        let (_dir, repo) = setup().await;
        let project = create_project(&repo, "myapp").await;
        let start = find_free_ports(21300, 1);

        let _listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, start))
            .expect("occupy the only candidate");

        let err = ensure_container_port_in(&repo, &project.id, start..=start)
            .await
            .expect_err("exhausted range must fail");
        assert!(
            matches!(
                err,
                crate::domain::projects::error::ProjectError::NoFreePort { .. }
            ),
            "expected NoFreePort, got: {err}"
        );

        // Nothing was persisted.
        let fetched = repo.get_by_id(&project.id).await.expect("get by id");
        assert_eq!(fetched.container_port, None);
    }

    #[tokio::test]
    async fn allocated_port_is_reused_for_life_even_when_occupied() {
        let (_dir, repo) = setup().await;
        let project = create_project(&repo, "myapp").await;
        let port = find_free_ports(21400, 1);
        assert!(
            repo.try_claim_container_port(&project.id, port)
                .await
                .expect("persist port")
        );

        // The port is busy (the project's own pod publishes it). ADR 0014:
        // the persisted port is returned as-is, never reallocated.
        let _listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))
            .expect("occupy the allocated port");

        let reused = ensure_container_port(&repo, &project.id)
            .await
            .expect("reuse persisted port");
        assert_eq!(reused, port);
    }

    #[tokio::test]
    async fn public_seam_allocates_within_the_default_high_range() {
        let (_dir, repo) = setup().await;
        let project = create_project(&repo, "myapp").await;

        let port = ensure_container_port(&repo, &project.id)
            .await
            .expect("allocate");
        assert!(CONTAINER_PORT_RANGE.contains(&port));
    }
}
