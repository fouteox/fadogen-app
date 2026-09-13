//! Units: the Quadlet files Fadogen generates for Podman.
//!
//! A Unit describes a container, a pod, a network or a volume that systemd
//! runs, in the local Machine as on a server (see `CONTEXT.md`). This module is
//! pure: it models Units and renders them as Quadlet text, nothing else.
//! Depositing files and driving systemd belong to the orchestration layer.

pub mod catalog;
pub mod model;
pub mod quadlet;
