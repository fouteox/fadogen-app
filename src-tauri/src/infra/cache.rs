//! Generic cache utilities for metadata.

use std::fmt::Display;
use std::future::Future;
use std::sync::Arc;
use tokio::sync::RwLock;

/// Gets metadata from cache or fetches it.
///
/// - If `force_refresh` is true: always fetch and update cache
/// - Else if cache exists: use cached value
/// - Else: return None
pub async fn get_or_fetch<T, E, F, Fut>(
    cache: &Arc<RwLock<Option<T>>>,
    force_refresh: bool,
    fetch_fn: F,
    log_prefix: &str,
) -> Option<T>
where
    T: Clone + Send + Sync,
    E: Display,
    F: FnOnce() -> Fut,
    Fut: Future<Output = std::result::Result<T, E>>,
{
    if force_refresh {
        match fetch_fn().await {
            Ok(data) => {
                *cache.write().await = Some(data.clone());
                Some(data)
            }
            Err(e) => {
                log::warn!("[{}] Failed to fetch: {}", log_prefix, e);
                // Return cached value as fallback if available
                cache.read().await.clone()
            }
        }
    } else {
        cache.read().await.clone()
    }
}

/// Returns the cached value if available; fetches once and updates cache if empty.
pub async fn get_or_fetch_once<T, E, F, Fut>(
    cache: &Arc<RwLock<Option<T>>>,
    fetch_fn: F,
    log_prefix: &str,
) -> Option<T>
where
    T: Clone + Send + Sync,
    E: Display,
    F: FnOnce() -> Fut,
    Fut: Future<Output = std::result::Result<T, E>>,
{
    let force_refresh = cache.read().await.is_none();
    get_or_fetch(cache, force_refresh, fetch_fn, log_prefix).await
}

/// Resolves `(latest_version, update_available)` from cached metadata.
///
/// Pass `installed_version: None` when the service is not installed — returns `(None, false)`.
pub async fn check_for_update<M, E, F, Fut>(
    installed_version: Option<&str>,
    cache: &Arc<RwLock<Option<M>>>,
    force_refresh: bool,
    fetch_fn: F,
    name: &str,
    get_latest: impl for<'a> Fn(&'a M) -> &'a str,
    is_update: impl Fn(&str, &str) -> bool,
) -> (Option<String>, bool)
where
    M: Clone + Send + Sync,
    E: Display,
    F: FnOnce() -> Fut,
    Fut: Future<Output = std::result::Result<M, E>>,
{
    let Some(installed) = installed_version else {
        return (None, false);
    };

    let Some(meta) = get_or_fetch(cache, force_refresh, fetch_fn, name).await else {
        return (None, false);
    };

    let latest = get_latest(&meta).to_owned();
    (Some(latest.clone()), is_update(installed, &latest))
}

/// Compares two semver version strings (e.g., "8.4.17" vs "8.4.19").
/// Returns true if `installed` < `latest`.
pub fn is_update_available(installed: &str, latest: &str) -> bool {
    let parse = |v: &str| -> Vec<u32> { v.split('.').filter_map(|s| s.parse().ok()).collect() };

    let installed_parts = parse(installed);
    let latest_parts = parse(latest);

    for (i, l) in installed_parts.iter().zip(latest_parts.iter()) {
        match i.cmp(l) {
            std::cmp::Ordering::Less => return true,
            std::cmp::Ordering::Greater => return false,
            std::cmp::Ordering::Equal => continue,
        }
    }

    // If all compared parts are equal, check if latest has more parts
    latest_parts.len() > installed_parts.len()
}
