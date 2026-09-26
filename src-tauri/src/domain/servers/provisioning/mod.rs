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
pub mod key_rotation;
pub mod known_hosts;
pub mod model;
pub mod output;
pub mod post_provision;
pub mod runner;
pub mod service;
pub mod transfer;
pub mod tunnel_rotation;

/// Wraps `value` in single quotes for safe interpolation into a remote shell
/// command, escaping any embedded single quotes via the `'\''` idiom.
///
/// Remote commands are sent as a single string to the target's shell, so every
/// interpolated path or variable must be quoted to avoid command injection.
pub(crate) fn shell_quote(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            quoted.push_str("'\\''");
        } else {
            quoted.push(ch);
        }
    }
    quoted.push('\'');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_quote_wraps_plain_values() {
        assert_eq!(shell_quote("/opt/fadogen"), "'/opt/fadogen'");
    }

    #[test]
    fn shell_quote_escapes_embedded_single_quotes() {
        // value: it's  ->  'it'\''s'
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
    }

    #[test]
    fn shell_quote_neutralizes_injection_attempt() {
        // Every metacharacter ends up inside a single-quoted literal, so the
        // shell treats the whole thing as one inert argument. Each `'` is
        // emitted as `'\''` (close-quote, escaped quote, reopen-quote).
        assert_eq!(
            shell_quote("x'; rm -rf /; echo '"),
            "'x'\\''; rm -rf /; echo '\\'''"
        );
    }
}
