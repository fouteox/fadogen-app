#[cfg(debug_assertions)]
pub const CA_NAME: &str = "Spin Local CA (Dev)";
#[cfg(not(debug_assertions))]
pub const CA_NAME: &str = "Spin Local CA";
pub const CA_VALIDITY_DAYS: i64 = 3650;
pub const SERVER_VALIDITY_DAYS: i64 = 365;
