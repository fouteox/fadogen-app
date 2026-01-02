use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Project {
    pub id: String,
    pub path: String,
    pub name: String,
    pub local_url: String,
    pub php_version: String,
    pub created_at: String,
    pub updated_at: String,
}
