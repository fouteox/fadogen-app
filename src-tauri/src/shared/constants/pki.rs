#[cfg(debug_assertions)]
pub const CA_NAME: &str = "Fadogen Local CA (Dev)";
#[cfg(not(debug_assertions))]
pub const CA_NAME: &str = "Fadogen Local CA";
pub const CA_VALIDITY_DAYS: i64 = 3650;
pub const SERVER_VALIDITY_DAYS: i64 = 365;
pub const SERVER_RENEWAL_DAYS: i64 = 30;
