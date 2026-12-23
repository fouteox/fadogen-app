//! The logical copy of a project's cache keys at its mode switch (ADR 0025).
//!
//! A Redis or Valkey instance has no database per project: the only thing
//! that tells one project's keys from another's is the prefix its
//! configuration gives them, which the `.env` derivation reads. The copy
//! works under those prefixes and touches nothing else, so the shared
//! native instance keeps serving every other project through the gesture.
//!
//! Each direction has its own shape. Into the pod, the member declares
//! itself a replica of the native instance through the host gateway, waits
//! for the full synchronization, becomes a master again and prunes what is
//! not the project's; back out, `MIGRATE ... COPY REPLACE KEYS` carries the
//! project's keys in batches, TTLs and all, without touching the rest of
//! the instance.
//!
//! The target is saved first, like every other copy, and the backup is the
//! RDB of a reserve server the member runs for the length of the phase: a
//! reserve replicates the target, keeps only the project's prefixes and
//! saves, and a restore starts one back from that file and migrates it into
//! the target. Nothing else reads an RDB, and nothing else bounds a backup
//! of an instance two modes share.

use std::path::{Path, PathBuf};

use crate::domain::services::datastore::model::ServiceVersion;
use crate::domain::services::error::Result;
use crate::domain::services::mode::copy_due::CopyMember;
use crate::domain::services::mode::data_copy::{
    self, BACKUP_CHANNEL, CopyDirection, MemberCopy, Phase, Side, WAIT_FOR,
};
use crate::domain::services::mode::engine::Platform;
use crate::domain::services::mode::native_link;
use crate::domain::services::mode::projects::{ProjectNativeInputs, ProjectPod};
use crate::domain::units::catalog::{self, CacheEngine, CachePrefixes};
use crate::infra::podman::PodmanPort;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::shell::Script;

mod scripts;
use scripts::cache_script;
pub(super) use scripts::member_client;

/// A project's cache member, as the copy addresses it on both sides.
///
/// The two sides share a port, like the database member: the project's
/// `.env` names it, the member listens on it inside its pod, and the
/// project's native instance IS the installed service listening on it
/// (ADR 0025).
#[derive(Debug, Clone, Copy)]
pub struct CacheMember<'a> {
    pub slug: &'a str,
    pub engine: CacheEngine,
    pub port: u16,
    /// The ACL user the project's `.env` names, which the member was
    /// started with; empty means the default user.
    pub username: &'a str,
    /// `REDIS_PASSWORD`; empty means no authentication, Laravel's default.
    pub password: &'a str,
    /// The key prefixes this project writes under, which bound everything
    /// the copy reads, prunes and migrates.
    pub prefixes: &'a [String],
}

/// One member's copy, everything its scripts need on both sides.
pub struct CacheCopy<'a> {
    pub direction: CopyDirection,
    pub member: CacheMember<'a>,
    /// The address the member reaches the host loopback on, an OS constant
    /// the app injects (ADR 0025).
    pub gateway: &'a str,
    /// Where the target's backup lives for the length of the gesture.
    pub backup_dir: &'a Path,
    /// How long the member may take to start, which bounds the wait of a
    /// copy into the container. `None` on the way back, where the gesture
    /// starts the member itself.
    pub member_start_timeout: Option<std::time::Duration>,
    /// The project this member belongs to, which the progress events name.
    pub project_id: &'a str,
}

impl<'a> CacheCopy<'a> {
    /// The copy a resolved pod's cache needs at its switch, `None` when
    /// nothing can cross: a project with no cache, a project whose keys
    /// carry no prefix of their own, a platform that runs no pod, or a
    /// native instance that is not the member's own engine and major on
    /// the shared port, the rule of same version is what lets a logical
    /// copy cross (ADR 0025), and the plan says so on the way back.
    pub fn of_pod(
        pod: &'a ProjectPod,
        installed: &[ServiceVersion],
        direction: CopyDirection,
        backup_dir: &'a Path,
        platform: Platform,
    ) -> Option<Self> {
        let cache = pod.cache.as_ref()?;
        let CachePrefixes::Known(prefixes) = &cache.prefixes else {
            return None;
        };
        let major = catalog::image_major(&cache.image.tag);
        data_copy::native_instance(
            installed,
            native_link::cache_service_type(cache.engine),
            major,
            cache.port,
        )?;
        Some(Self {
            direction,
            member: CacheMember {
                slug: &pod.slug,
                engine: cache.engine,
                port: cache.port,
                username: &cache.username,
                password: &cache.password,
                prefixes,
            },
            gateway: platform.host_gateway()?,
            backup_dir,
            member_start_timeout: Some(pod.member_start_timeout(CopyMember::Cache)),
            project_id: &pod.project_id,
        })
    }

    /// This cache member's copy, as the shared frame runs it.
    pub(super) fn member_copy(&self) -> MemberCopy<'_> {
        let container = catalog::project_cache_container_name(self.member.slug);
        MemberCopy {
            direction: self.direction,
            service: format!("{container}.service"),
            container,
            backup: backup_path(self),
            start_timeout: self.member_start_timeout,
            name: self.member.slug,
            project_id: self.project_id,
        }
    }
}

/// Where the target's backup file lives: one per member, keyed like its
/// volume, so two projects, or one project's two engines, never collide.
fn backup_path(copy: &CacheCopy<'_>) -> PathBuf {
    backup_file(copy.backup_dir, copy.member.slug, copy.direction)
}

/// The backup of the cache member of the project named `slug`.
pub(super) fn backup_file(backup_dir: &Path, slug: &str, direction: CopyDirection) -> PathBuf {
    backup_dir.join(format!("{slug}.{}.rdb.gz", direction.in_backup_name()))
}

/// What a return to the Native mode needs of the project's cache, read on
/// the state the plan has just settled: the `.env`'s port and the
/// instances the machine now has, never what preceded them.
pub struct NativeReturnCache {
    gateway: &'static str,
    slug: String,
    engine: CacheEngine,
    major: String,
    port: u16,
    username: String,
    password: String,
    prefixes: Vec<String>,
    project_id: String,
}

impl NativeReturnCache {
    /// `None` when nothing can cross: a project with no cache, keys with
    /// no prefix of their own, a pod that never deposited a cache member,
    /// or a native instance that is not that member's engine and major on
    /// the port the `.env` names, the rule of same version, which the
    /// plan has already warned about (ADR 0025).
    pub fn read(inputs: &ProjectNativeInputs, platform: Platform) -> Option<Self> {
        let (Some(derived), Some(gateway)) =
            (inputs.derived.cache.as_ref(), platform.host_gateway())
        else {
            return None;
        };
        let CachePrefixes::Known(prefixes) = &derived.prefixes else {
            return None;
        };
        let (engine, major) = inputs.deposited_cache.as_ref()?;
        data_copy::native_instance(
            &inputs.installed,
            native_link::cache_service_type(*engine),
            major,
            derived.port,
        )?;
        Some(Self {
            gateway,
            slug: inputs.slug.clone(),
            engine: *engine,
            major: major.clone(),
            port: derived.port,
            username: derived.username.clone(),
            password: derived.password.clone(),
            prefixes: prefixes.clone(),
            project_id: inputs.project_id.clone(),
        })
    }

    /// The native instance this return writes to, by its service id.
    pub(super) fn target_instance(&self) -> String {
        ServiceVersion::make_id(native_link::cache_service_type(self.engine), &self.major)
    }

    /// This return as the copy takes it.
    pub fn copy<'a>(&'a self, backup_dir: &'a Path) -> CacheCopy<'a> {
        CacheCopy {
            direction: CopyDirection::ToNative,
            member: CacheMember {
                slug: &self.slug,
                engine: self.engine,
                port: self.port,
                username: &self.username,
                password: &self.password,
                prefixes: &self.prefixes,
            },
            gateway: self.gateway,
            backup_dir,
            member_start_timeout: None,
            project_id: &self.project_id,
        }
    }
}

/// Copies one project's cache keys across its switch.
pub async fn copy_cache(
    podman: &impl PodmanPort,
    copy: &CacheCopy<'_>,
    emitter: &EventEmitter,
) -> Result<data_copy::Crossing> {
    // A cache has nothing to probe before its copy: every key crosses.
    data_copy::run_member_copy(
        podman,
        &copy.member_copy(),
        emitter,
        None,
        |phase, backup| cache_script(copy, phase, backup),
    )
    .await
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod readiness;

/// The copy against the real pinned images, one container playing the pod's
/// member and another playing the native instance. Run only on an ephemeral
/// CI host: it starts servers, and the production transport remains
/// [`PodmanPort`].
#[cfg(test)]
mod image_tests;
