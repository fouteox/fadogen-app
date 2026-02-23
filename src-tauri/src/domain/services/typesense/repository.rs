//! SQLite repository for Typesense service.

use super::model::TypesenseConfig;
use crate::domain::services::core::singleton_repo::singleton_repository;

singleton_repository!("installed_typesense", "port", TypesenseConfig);
