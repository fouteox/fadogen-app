//! Completion and recovery shared by default switches and removals.

use super::{
    reconciliation::reconcile_default_version_projects, repair_php_default_state, require_installed,
};
use crate::AppState;
use crate::commands::services::native_octane::{self, FrankenphpNeed};
use crate::domain::services::{
    core::markers,
    error::ServiceError,
    php::{model::SERVICE_ID, repository},
};
use crate::error::{AppError, Result};

pub(super) fn restore_marker(version: &str) -> std::result::Result<(), String> {
    markers::set_default(SERVICE_ID, version)
        .map_err(|e| format!("the default marker could not be rewritten: {e}"))
}

/// A committed change always runs its remaining gestures, even if an earlier
/// one failed. A failed repair must survive a later successful pod retry.
#[derive(Default)]
pub(super) struct Mutation {
    failure: Option<AppError>,
    unrepaired: bool,
}

impl Mutation {
    pub(super) fn partial(failure: ServiceError, repair_failure: Option<String>) -> Self {
        match repair_failure {
            None => Self {
                failure: Some(failure.into()),
                unrepaired: false,
            },
            Some(detail) => Self {
                failure: Some(ServiceError::InitFailed(format!("{failure}; {detail}")).into()),
                unrepaired: true,
            },
        }
    }

    fn record(&mut self, failure: AppError) {
        self.failure = Some(match self.failure.take() {
            Some(original) => ServiceError::InitFailed(format!("{original}; {failure}")).into(),
            None => failure,
        });
    }

    pub(super) async fn reconcile(&mut self, state: &AppState) {
        if let Err(e) = reconcile_default_version_projects(state).await {
            self.record(e);
        }
    }

    pub(super) async fn finish(self, state: &AppState) -> Result<()> {
        if !self.unrepaired {
            repair_php_default_state(state).await;
        }
        let Some(failure) = self.failure else {
            return Ok(());
        };
        if self.unrepaired {
            state
                .record_php_mutation_reconciliation_error(&failure)
                .await;
        } else {
            state.record_startup_reconciliation_error(&failure).await;
        }
        Err(failure)
    }
}

pub(super) async fn switch(state: &AppState, version: &str) -> Result<()> {
    require_installed(version)?;
    let mut mutation = Mutation::default();
    let reconcile = {
        let _mode_guard =
            native_octane::lock_with_frankenphp(state, FrankenphpNeed::NewDefault(version)).await?;
        // A removal can finish while this switch waits for the mode lock.
        require_installed(version)?;
        // An unreadable listing must not pass for "no container project":
        // that would skip the image guard, persist an unsupported default
        // and report success (review of PR #63).
        let container_default = state
            .projects
            .service
            .has_container_projects_on_default_php()
            .await?;
        if container_default {
            crate::domain::services::mode::images::require_frankenphp_image_for_default(version)?;
        }
        if let Err(failure) = state
            .php
            .service
            .switch_default(version, &state.caddy.running)
            .await
        {
            if !repository::get_default_php_version(&state.db)
                .await
                .is_ok_and(|current| current == version)
            {
                return Err(failure.into());
            }
            mutation = Mutation::partial(failure, restore_marker(version).err());
        }
        // A Reverb failure must not prevent Octane and the pods from moving.
        if let Err(e) = crate::domain::services::orchestration::restart_php_dependents(
            &state.emitter,
            &state.db,
            &state.reverb,
        )
        .await
        {
            mutation.record(e.into());
        }
        native_octane::restart_default_version_native_octane(state).await;
        container_default
    };
    if reconcile {
        mutation.reconcile(state).await;
    }
    mutation.finish(state).await
}
