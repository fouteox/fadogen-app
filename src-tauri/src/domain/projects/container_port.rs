//! Per-project published container port allocation (ADR 0014), and the
//! loopback ports of a project's native Octane server (ADR 0028).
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

/// Called on start only, after stopping the previous process group.
pub async fn process_port(repo: &SqliteProjectRepository, project_id: &str) -> Result<u16> {
    process_port_in(repo, project_id, CONTAINER_PORT_RANGE).await
}

// Readiness checks every listener on this port, including IPv6 and
// non-loopback addresses. Do not allocate a port it would reject.
fn process_port_available(port: u16) -> bool {
    port_check::is_port_bindable(port)
        && matches!(port_check::listening_socket_holders(port), Ok(None))
}

async fn process_port_in(
    repo: &SqliteProjectRepository,
    project_id: &str,
    range: RangeInclusive<u16>,
) -> Result<u16> {
    let previous = repo.get_by_id(project_id).await?.process_port;
    if let Some(port) = previous
        && process_port_available(port)
    {
        return Ok(port);
    }
    let (start, end) = (*range.start(), *range.end());
    for candidate in range {
        if process_port_available(candidate)
            && repo
                .replace_process_port(project_id, previous, candidate)
                .await?
        {
            return Ok(candidate);
        }
    }
    Err(ProjectError::NoFreePort { start, end })
}

/// The loopback ports of the project's native Octane server, the server's
/// and its admin API's, allocated together at its first native Octane start
/// and kept until another program takes one of them (ADR 0028). They come from the range of the published
/// ports, and the claim refuses a port any project holds, for its pod or
/// for its own native Octane. An allocated pair is returned as-is.
pub async fn ensure_octane_ports(
    repo: &SqliteProjectRepository,
    project_id: &str,
) -> Result<(u16, u16)> {
    ensure_octane_ports_in(repo, project_id, CONTAINER_PORT_RANGE).await
}

/// Range-parametrized core of [`ensure_octane_ports`].
async fn ensure_octane_ports_in(
    repo: &SqliteProjectRepository,
    project_id: &str,
    range: RangeInclusive<u16>,
) -> Result<(u16, u16)> {
    let allocated = |project: &crate::domain::projects::Project| {
        project.octane_port.zip(project.octane_admin_port)
    };
    if let Some(ports) = allocated(&repo.get_by_id(project_id).await?) {
        return Ok(ports);
    }
    let (start, end) = (*range.start(), *range.end());
    // The server binds both loopback addresses (ADR 0028): a port held on
    // either is never one of the pair, and neither is a port any project
    // holds. Octane takes each port on its own option, so the two need not
    // be adjacent: the first two free candidates make the pair.
    let mut pair: Vec<u16> = Vec::with_capacity(2);
    for port in range.filter(|port| port_check::is_loopback_port_bindable(*port)) {
        if repo.is_port_held(port).await? {
            continue;
        }
        pair.push(port);
        let [server, admin] = pair[..] else {
            continue;
        };
        if repo
            .try_claim_octane_ports(project_id, server, admin)
            .await?
        {
            return Ok((server, admin));
        }
        // A concurrent allocation for this same project won: it is final.
        if let Some(ports) = allocated(&repo.get_by_id(project_id).await?) {
            return Ok(ports);
        }
        // Another project claimed one of the two meanwhile: the one it left
        // free pairs with the next candidate.
        pair.clear();
        if !repo.is_port_held(admin).await? {
            pair.push(admin);
        } else if !repo.is_port_held(server).await? {
            pair.push(server);
        }
    }
    Err(ProjectError::NoFreePort { start, end })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::projects::DevMode;
    use crate::domain::projects::model::{CreateProjectRequest, Project, VERSION_DEFAULT};
    use sqlx::SqlitePool;
    use std::net::{Ipv4Addr, SocketAddrV4, TcpListener};

    async fn create_project(repo: &SqliteProjectRepository, name: &str) -> Project {
        repo.create(
            CreateProjectRequest {
                name: name.to_string(),
                path: format!("/projects/{name}"),
                watched_directory_id: None,
                mode: DevMode::Native,
                container_born_on: false,
                octane: false,
            },
            &format!("https://{name}.dev.localhost"),
            VERSION_DEFAULT,
        )
        .await
        .expect("create project")
    }

    /// Binds `count` consecutive loopback ports, the first free run from
    /// `from`, and keeps them bound: a test releases the ones the allocator
    /// must find free and keeps the ones it must find busy, so no other
    /// process can take a port between the probe and the occupation. Tests
    /// run in parallel, so each one scans from its own base to keep them
    /// from racing for the same ports.
    fn bind_free_ports(from: u16, count: u16) -> (u16, Vec<TcpListener>) {
        let mut start = from;
        loop {
            let held: Vec<TcpListener> = (start..start + count)
                .map_while(|p| TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, p)).ok())
                .collect();
            if held.len() == usize::from(count) {
                return (start, held);
            }
            start += 1;
        }
    }

    #[sqlx::test]
    async fn an_ipv6_listener_blocks_both_reuse_and_new_assignment(pool: SqlitePool) {
        let repo = SqliteProjectRepository::new(pool);
        let project = create_project(&repo, "server").await;
        let (first, held) = bind_free_ports(26200, 2);
        drop(held);
        let Ok(_listener) = TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, first)) else {
            return;
        };
        assert!(
            repo.replace_process_port(&project.id, None, first)
                .await
                .unwrap()
        );
        assert_eq!(
            process_port_in(&repo, &project.id, first..=first + 1)
                .await
                .unwrap(),
            first + 1
        );
    }

    #[sqlx::test]
    async fn a_foreign_listener_moves_only_the_native_process_port(pool: SqlitePool) {
        let repo = SqliteProjectRepository::new(pool);
        let project = create_project(&repo, "server").await;
        let other = create_project(&repo, "other").await;
        let (first, mut held) = bind_free_ports(26100, 3);
        let range = first..=first + 2;
        assert!(
            repo.try_claim_container_port(&other.id, first + 1)
                .await
                .unwrap()
        );
        assert!(
            repo.replace_process_port(&project.id, None, first)
                .await
                .unwrap()
        );
        drop(held.pop());
        let next = process_port_in(&repo, &project.id, range.clone())
            .await
            .unwrap();
        assert_eq!(next, first + 2);
        drop(held);
        assert_eq!(
            process_port_in(&repo, &project.id, range).await.unwrap(),
            next
        );
        assert!(
            !repo
                .try_claim_octane_ports(&other.id, first, next)
                .await
                .unwrap()
        );
        assert_eq!(
            repo.get_by_id(&project.id).await.unwrap().process_port,
            Some(next)
        );
    }

    #[sqlx::test]
    async fn allocates_persists_and_returns_same_port_on_next_call(pool: SqlitePool) {
        let repo = SqliteProjectRepository::new(pool);
        let project = create_project(&repo, "myapp").await;
        let (start, held) = bind_free_ports(21000, 1);
        drop(held);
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

    #[sqlx::test]
    async fn skips_port_occupied_on_loopback(pool: SqlitePool) {
        let repo = SqliteProjectRepository::new(pool);
        let project = create_project(&repo, "myapp").await;
        let (start, mut held) = bind_free_ports(21100, 2);

        // The first candidate stays occupied on the loopback, as gvproxy
        // would hold it, and the second is released.
        let _occupied = held.remove(0);
        drop(held);

        let port = ensure_container_port_in(&repo, &project.id, start..=start + 1)
            .await
            .expect("allocate");
        assert_eq!(port, start + 1);
    }

    #[sqlx::test]
    async fn skips_port_allocated_to_another_project(pool: SqlitePool) {
        let repo = SqliteProjectRepository::new(pool);
        let owner = create_project(&repo, "owner").await;
        let newcomer = create_project(&repo, "newcomer").await;
        let (start, held) = bind_free_ports(21200, 2);
        drop(held);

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

    #[sqlx::test]
    async fn errors_when_range_is_exhausted(pool: SqlitePool) {
        let repo = SqliteProjectRepository::new(pool);
        let project = create_project(&repo, "myapp").await;
        // The only candidate stays occupied.
        let (start, _occupied) = bind_free_ports(21300, 1);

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

    #[sqlx::test]
    async fn allocated_port_is_reused_for_life_even_when_occupied(pool: SqlitePool) {
        let repo = SqliteProjectRepository::new(pool);
        let project = create_project(&repo, "myapp").await;
        // The port stays busy, as the project's own pod publishes it.
        let (port, _occupied) = bind_free_ports(21400, 1);
        assert!(
            repo.try_claim_container_port(&project.id, port)
                .await
                .expect("persist port")
        );

        // ADR 0014: the persisted port is returned as-is, never
        // reallocated.

        let reused = ensure_container_port(&repo, &project.id)
            .await
            .expect("reuse persisted port");
        assert_eq!(reused, port);
    }

    #[sqlx::test]
    async fn octane_ports_are_allocated_together_and_kept_for_life(pool: SqlitePool) {
        let repo = SqliteProjectRepository::new(pool);
        let project = create_project(&repo, "myapp").await;
        let (start, held) = bind_free_ports(21500, 2);
        drop(held);

        let ports = ensure_octane_ports_in(&repo, &project.id, start..=start + 1)
            .await
            .expect("allocate");
        assert_eq!(ports, (start, start + 1));
        let fetched = repo.get_by_id(&project.id).await.expect("get by id");
        assert_eq!(
            (fetched.octane_port, fetched.octane_admin_port),
            (Some(start), Some(start + 1))
        );
        // Kept for life: returned as-is, even with both ports now busy.
        let _busy = bind_free_ports(start, 2);
        assert_eq!(
            ensure_octane_ports(&repo, &project.id)
                .await
                .expect("reuse"),
            ports
        );
    }

    #[sqlx::test]
    async fn octane_ports_skip_busy_ports_and_those_any_project_holds(pool: SqlitePool) {
        let repo = SqliteProjectRepository::new(pool);
        let owner = create_project(&repo, "owner").await;
        let other = create_project(&repo, "other").await;
        let newcomer = create_project(&repo, "newcomer").await;
        let (start, mut held) = bind_free_ports(21600, 6);
        // start: busy on the loopback; start + 1: another project's pod;
        // start + 2 and start + 3: another project's native Octane.
        let _occupied = held.remove(0);
        drop(held);
        assert!(
            repo.try_claim_container_port(&owner.id, start + 1)
                .await
                .unwrap()
        );
        assert!(
            repo.try_claim_octane_ports(&other.id, start + 2, start + 3)
                .await
                .unwrap()
        );

        let ports = ensure_octane_ports_in(&repo, &newcomer.id, start..=start + 5)
            .await
            .expect("allocate");
        assert_eq!(ports, (start + 4, start + 5));
        // The pod of a project never takes a port a native Octane holds.
        assert!(
            !repo
                .try_claim_container_port(&newcomer.id, start + 3)
                .await
                .unwrap()
        );
        assert!(
            !repo
                .try_claim_container_port(&newcomer.id, start + 5)
                .await
                .unwrap()
        );
    }

    #[sqlx::test]
    async fn octane_ports_pair_two_free_ports_that_are_not_adjacent(pool: SqlitePool) {
        let repo = SqliteProjectRepository::new(pool);
        let owner = create_project(&repo, "owner").await;
        let other = create_project(&repo, "other").await;
        let newcomer = create_project(&repo, "newcomer").await;
        let (start, held) = bind_free_ports(21900, 5);
        drop(held);
        // Every adjacent pair holds a claimed port: start + 1 is a pod's,
        // start + 3 another project's native Octane, whose admin port is
        // outside the range.
        assert!(
            repo.try_claim_container_port(&owner.id, start + 1)
                .await
                .unwrap()
        );
        assert!(
            repo.try_claim_octane_ports(&other.id, start + 3, start + 10)
                .await
                .unwrap()
        );

        let ports = ensure_octane_ports_in(&repo, &newcomer.id, start..=start + 4)
            .await
            .expect("allocate");
        assert_eq!(ports, (start, start + 2));
    }

    #[sqlx::test]
    async fn a_pair_another_program_took_is_traded_for_a_free_one(pool: SqlitePool) {
        let repo = SqliteProjectRepository::new(pool);
        let project = create_project(&repo, "myapp").await;
        let (start, held) = bind_free_ports(22000, 4);
        drop(held);
        let first = ensure_octane_ports_in(&repo, &project.id, start..=start + 3)
            .await
            .expect("allocate");
        assert_eq!(first, (start, start + 1));
        // Another program listens on the server port while the app is away.
        let _foreign = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, start))
            .expect("the port is free");

        // A release names the pair it gives up: a stale one changes nothing.
        repo.release_octane_ports(&project.id, start + 2, start + 3)
            .await
            .expect("release");
        assert_eq!(
            ensure_octane_ports_in(&repo, &project.id, start..=start + 3)
                .await
                .expect("kept"),
            first
        );
        repo.release_octane_ports(&project.id, first.0, first.1)
            .await
            .expect("release");
        let traded = ensure_octane_ports_in(&repo, &project.id, start..=start + 3)
            .await
            .expect("allocate again");
        assert_eq!(traded, (start + 1, start + 2));
    }

    #[sqlx::test]
    async fn octane_ports_skip_a_port_held_on_the_ipv6_loopback_only(pool: SqlitePool) {
        use std::net::{Ipv6Addr, SocketAddrV6};
        let repo = SqliteProjectRepository::new(pool);
        let project = create_project(&repo, "myapp").await;
        let (start, held) = bind_free_ports(21800, 3);
        drop(held);
        // The IPv4 bind of the port still succeeds beside this listener.
        let Ok(_v6) = TcpListener::bind(SocketAddrV6::new(Ipv6Addr::LOCALHOST, start, 0, 0)) else {
            eprintln!("no IPv6 loopback on this host, nothing to hold there");
            return;
        };

        let ports = ensure_octane_ports_in(&repo, &project.id, start..=start + 2)
            .await
            .expect("allocate");
        assert_eq!(ports, (start + 1, start + 2));
    }

    #[sqlx::test]
    async fn octane_ports_need_two_free_ports(pool: SqlitePool) {
        let repo = SqliteProjectRepository::new(pool);
        let project = create_project(&repo, "myapp").await;
        let (start, held) = bind_free_ports(21700, 1);
        drop(held);

        let err = ensure_octane_ports_in(&repo, &project.id, start..=start)
            .await
            .expect_err("one port is not a pair");
        assert!(
            matches!(
                err,
                crate::domain::projects::error::ProjectError::NoFreePort { .. }
            ),
            "expected NoFreePort, got: {err}"
        );
        let fetched = repo.get_by_id(&project.id).await.expect("get by id");
        assert_eq!(
            (fetched.octane_port, fetched.octane_admin_port),
            (None, None)
        );
    }

    #[sqlx::test]
    async fn public_seam_allocates_within_the_default_high_range(pool: SqlitePool) {
        let repo = SqliteProjectRepository::new(pool);
        let project = create_project(&repo, "myapp").await;

        let port = ensure_container_port(&repo, &project.id)
            .await
            .expect("allocate");
        assert!(CONTAINER_PORT_RANGE.contains(&port));
    }
}
