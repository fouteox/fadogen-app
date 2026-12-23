//! Reconcile a project's database identity without replacing its volume.
//!
//! Image environment is bootstrap-only. A stable administrator, scoped to
//! the volume, creates application identities after an active start. A
//! separate receipt survives OFF deposits, failed SQL and application exits.

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::domain::services::error::{Result, ServiceError};
use crate::domain::units::catalog::{DatabaseEngine, ProjectDatabase};
use crate::infra::podman::PodmanPort;
use crate::shared::shell::{Script, shell_quote};

use super::copy_due::CopyMember;
use super::member_wait::{self, Settled, Unsettled};
use super::projects::{self, ProjectPod};

/// The two roles the reconciliation reserves, which the data copy borrows:
/// the volume's bootstrap superuser, and the role every application login
/// starts its sessions as and every object of the project belongs to.
pub(super) const POSTGRES_ADMIN: &str = crate::domain::units::catalog::POSTGRESQL_ADMIN_ROLE;
pub(super) const POSTGRES_OWNER: &str = "_fadogen_owner";

/// How many tables a project's PostgreSQL database holds, partitioned and
/// foreign ones included, whatever schema they are in.
pub(super) const POSTGRES_TABLES_COUNT: &str = "SELECT count(*) FROM pg_catalog.pg_class c JOIN \
     pg_catalog.pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind IN ('r', 'p', 'f') AND \
     n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname !~ '^pg_';";

mod credentials;
pub use credentials::{administrator_password, recorded_administrator_password};
mod scripts;
use scripts::reconciliation_script;
pub(super) use scripts::{MysqlClient, WAIT_READY, application_client, literal, mysql_identifier};

fn receipt_path(reference_dir: &Path, pod: &ProjectPod, database: &ProjectDatabase) -> PathBuf {
    state_path(
        reference_dir,
        &pod.slug,
        &pod.volume_key,
        database.engine,
        crate::domain::units::catalog::image_major(&database.image.tag),
        "applied",
    )
}

fn state_path(
    reference_dir: &Path,
    slug: &str,
    volume_key: &str,
    engine: DatabaseEngine,
    major: &str,
    suffix: &str,
) -> PathBuf {
    let volume = crate::domain::units::catalog::member_volume_name(
        slug,
        volume_key,
        &format!(
            "{}{major}",
            crate::domain::units::catalog::database_engine_key(engine)
        ),
    );
    state_directory(reference_dir).join(format!("{volume}.{suffix}"))
}

fn state_directory(reference_dir: &Path) -> PathBuf {
    reference_dir.join(".database")
}

fn private_directory(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        std::fs::File::open(parent)?.sync_all()?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub fn validate(database: &ProjectDatabase) -> Result<()> {
    if [
        database.database.as_str(),
        database.username.as_str(),
        database.password.as_str(),
    ]
    .iter()
    .any(|value| value.contains('\0'))
        || database.username.chars().any(char::is_control)
        || database.database.chars().any(char::is_control)
        || database.username.is_empty()
        || database.database.is_empty()
        || (database.engine == DatabaseEngine::PostgreSql
            && [POSTGRES_ADMIN, POSTGRES_OWNER].contains(&database.username.as_str()))
    {
        return Err(ServiceError::InvalidInput(
            "invalid or reserved project database identity".into(),
        ));
    }
    Ok(())
}

fn desired(database: &ProjectDatabase) -> String {
    serde_json::json!([
        database.database,
        database.username,
        database.password,
        database.port
    ])
    .to_string()
}

/// A recreated Machine has new volumes despite retained host receipts.
/// Forget only runtime assertions, never the credentials used to bootstrap
/// those volumes again. This runs before depositing any new Units.
pub fn invalidate_receipts(reference_dir: &Path) -> Result<()> {
    let directory = state_directory(reference_dir);
    let entries = match std::fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    for entry in entries {
        let path = entry?.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "applied")
        {
            std::fs::remove_file(path)?;
        }
    }
    #[cfg(unix)]
    std::fs::File::open(directory)?.sync_all()?;
    Ok(())
}

/// The receipt participates in pod planning: after partial SQL, reverting
/// the .env to an older rendering must not mistake that rendering's marker
/// for proof of the database state.
pub fn needs_reconciliation(reference_dir: &Path, pod: &ProjectPod) -> bool {
    pod.database.as_ref().is_some_and(|database| {
        let receipt = receipt_path(reference_dir, pod, database);
        std::fs::read_to_string(receipt).map_or(true, |value| value != desired(database))
    })
}

/// What the database half of the post-gesture boundary leaves to the rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Identity {
    /// The member's identity is the one its receipt records, or the pod has
    /// no database member: the other members and the marker may follow.
    Reconciled,
    /// The member is stopped with pending SQL: the pod keeps its old marker,
    /// and the next active gesture finishes this work before recording it.
    Pending,
}

/// Completes the shared post-gesture boundary of switches and startup: the
/// database identity, then the other members and the marker. A gesture runs
/// the two halves itself, with the data copy between them, which needs the
/// identity and nothing of the other members (issue #496).
pub async fn finish(
    podman: &impl PodmanPort,
    reference_dir: &Path,
    pod: &ProjectPod,
) -> Result<()> {
    match reconcile_identity(podman, reference_dir, pod).await? {
        Identity::Reconciled => finish_members(podman, reference_dir, pod).await,
        Identity::Pending => Ok(()),
    }
}

/// The database half of [`finish`]: waits for the member and reconciles its
/// identity when its receipt is not current.
pub async fn reconcile_identity(
    podman: &impl PodmanPort,
    reference_dir: &Path,
    pod: &ProjectPod,
) -> Result<Identity> {
    if let Some(database) = &pod.database {
        let receipt = receipt_path(reference_dir, pod, database);
        let expected = desired(database);
        let previous = match std::fs::read_to_string(&receipt) {
            Ok(value) => Some(value),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        if previous.as_deref() != Some(expected.as_str()) {
            // The gesture drives the pod's service alone and its members
            // start behind it: one still `activating` is waited for, within
            // the start timeout its own Unit writes (issue #203).
            let service = format!("fadogen-{}-db.service", pod.slug);
            let bound = pod.member_start_timeout(CopyMember::Database);
            match member_wait::settled(podman, &service, bound).await {
                Ok(Settled::Inactive) => return Ok(Identity::Pending),
                Ok(Settled::Failed) if !pod.enabled => return Ok(Identity::Pending),
                Ok(Settled::Failed) => {
                    return Err(failure(pod, "database member failed before reconciliation"));
                }
                Ok(Settled::Active) => {}
                Err(Unsettled::Unobserved) => {
                    return Err(failure(pod, "database activity could not be observed"));
                }
                Err(Unsettled::TimedOut(bound)) => {
                    return Err(failure(
                        pod,
                        &Unsettled::still_activating("database member", bound),
                    ));
                }
                Err(Unsettled::Indeterminate) => {
                    return Err(failure(pod, "database activity is indeterminate"));
                }
            }
            // Retire the old assertion before changing server state. A
            // failed probe may follow successful ALTERs; preserving the old
            // receipt would falsely accept a later .env rollback.
            if previous.is_some() {
                std::fs::remove_file(&receipt)?;
                #[cfg(unix)]
                std::fs::File::open(state_directory(reference_dir))?.sync_all()?;
            }
            reconcile(podman, &format!("fadogen-{}-db", pod.slug), database)
                .await
                .map_err(|phase| {
                    // The phase is one of a few fixed words and never the
                    // client's own output, which can echo whole queries.
                    log::warn!(
                        "[Mode] Identity reconciliation of {} stopped: {phase}",
                        pod.slug
                    );
                    failure(
                        pod,
                        "database identity reconciliation failed; retry the project gesture",
                    )
                })?;
            let directory = &state_directory(reference_dir);
            private_directory(directory)?;
            let mut file = tempfile::NamedTempFile::new_in(directory)?;
            file.write_all(expected.as_bytes())?;
            file.as_file().sync_all()?;
            file.persist(receipt).map_err(|e| e.error)?;
        }
    }
    Ok(Identity::Reconciled)
}

/// The rest of [`finish`], once the identity is reconciled. The Garage
/// member, where a pod carries one, is initialized before the marker: a pod
/// whose cluster could not be initialized is not applied, and the next
/// gesture or launch comes back to it (ADR 0025).
pub async fn finish_members(
    podman: &impl PodmanPort,
    reference_dir: &Path,
    pod: &ProjectPod,
) -> Result<()> {
    if super::garage_member::finish(podman, pod).await? == super::garage_member::Finished::Pending {
        return Ok(());
    }
    projects::mark_applied(reference_dir, pod)?;
    Ok(())
}

fn failure(pod: &ProjectPod, detail: &str) -> ServiceError {
    ServiceError::UnitFailed {
        name: pod.pod_service(),
        detail: detail.into(),
    }
}

/// SQL and credentials travel over stdin; neither transport errors nor SQL
/// stderr are reflected to logs, where client errors can echo whole queries.
pub(super) async fn reconcile(
    podman: &impl PodmanPort,
    container: &str,
    database: &ProjectDatabase,
) -> Result<()> {
    validate(database)?;
    let script = reconciliation_script(database)?;
    let output = podman
        .exec_script(&shell_quote(container), &script)
        .await
        .map_err(|_| ServiceError::InitFailed("database reconciliation transport failed".into()))?;
    if !output.success() {
        let phase = match output.code {
            Some(10) => "database readiness timed out",
            Some(20) => "database identity SQL failed",
            Some(30) => "database TCP authentication failed",
            Some(40) => "the database named no rules file of its own",
            _ => "database reconciliation failed",
        };
        return Err(ServiceError::InitFailed(phase.into()));
    }
    Ok(())
}

#[cfg(test)]
mod image_tests;
#[cfg(test)]
mod tests;
