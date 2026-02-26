//! Bun version persistence.

use crate::domain::services::core::companion_repo::companion_repo;

companion_repo!(bun, "installed_bun", removable);
