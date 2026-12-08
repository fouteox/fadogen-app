//! What the app and the shim share: the index of the projects and of where
//! each runs its PHP, which the app writes and the shim reads, how a run is
//! carried into a pod, and where a native PHP reads its configuration.

pub mod php_ini;
pub mod projects;
