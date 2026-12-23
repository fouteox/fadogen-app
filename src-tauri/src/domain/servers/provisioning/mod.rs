//! VPS provisioning: bootstrap a remote host and run Ansible on-target.
//!
//! Ansible has no native control node on Windows (it relies on POSIX `fork()`),
//! so instead of running a control node locally we SSH into the target, install
//! uv + ansible-core *there*, push the playbooks, and run
//! `ansible-playbook -c local`. This module owns that orchestration on top of
//! [`crate::infra::ssh::SshClient`].

pub mod assets;
pub mod bootstrap;
pub mod bootstrap_rotation;
pub mod dns01_token;
mod key_removal;
pub mod key_rotation;
pub mod known_hosts;
pub mod model;
pub mod output;
pub mod post_provision;
pub mod rotation_attempts;
pub mod runner;
pub mod service;
pub mod transfer;
pub mod tunnel_rotation;

pub(crate) use key_removal::{retire_deployed_keys, revoke_bootstrap_key};
