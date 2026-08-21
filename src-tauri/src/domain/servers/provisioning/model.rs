//! Domain types shared across the provisioning pipeline.

/// An event emitted while a playbook runs, for the caller to surface in the UI.
pub enum ProvisioningEvent {
    /// A high-level progress label derived from a `TASK [...]` header
    /// (e.g. `"Applying: geerlingguy.docker"`).
    Progress(String),
    /// A raw output line from the playbook run.
    Log(String),
}
