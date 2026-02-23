//! SQLite repository for Reverb service.

use super::model::ReverbConfig;
use crate::domain::services::core::singleton_repo::singleton_repository;

singleton_repository!("installed_reverb", "port", ReverbConfig);
