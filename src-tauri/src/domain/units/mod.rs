//! Units: the Quadlet files Spin generates for Podman.
//!
//! A Unit describes a container, a network or a volume that systemd runs,
//! in the local Machine as on a server (see `CONTEXT.md`). This module is
//! pure: it models Units and renders them as Quadlet text, nothing else.
//! Depositing files and driving systemd belong to the orchestration layer.

// `expect` rather than `allow`: the attribute flags itself once the module
// gains a caller.
#![expect(
    dead_code,
    reason = "foundation module, first consumed by the Mailpit Unit orchestration (#7)"
)]

pub mod catalog;
pub mod model;
pub mod quadlet;
