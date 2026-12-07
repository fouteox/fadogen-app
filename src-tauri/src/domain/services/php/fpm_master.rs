//! Resolution of the PHP-FPM master behind a process found on a port.
//!
//! On Linux every worker inherits the master's listening socket, so reading
//! the port often yields a worker, and the master respawns a killed worker.
//! The orphan cleanup walks up to the master before killing.

use std::collections::{HashMap, HashSet};
use sysinfo::{ProcessesToUpdate, System};

/// Process name of a PHP-FPM master and of its workers. It fits the 15
/// characters the Linux kernel keeps of a process name.
const FPM_PROCESS_NAME: &str = "php-fpm";

/// One row of a [`ProcessTable`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ProcessEntry {
    pub(super) parent: Option<u32>,
    pub(super) name: String,
}

/// Snapshot of the running processes, keyed by PID.
pub(super) type ProcessTable = HashMap<u32, ProcessEntry>;

/// Reads the live process table.
pub(super) fn snapshot() -> Result<ProcessTable, sysinfo::Error> {
    let mut sys = System::new()?;
    sys.refresh_processes(ProcessesToUpdate::All, true);
    Ok(sys
        .processes()
        .iter()
        .map(|(pid, process)| {
            (
                pid.as_u32(),
                ProcessEntry {
                    parent: process.parent().map(|parent| parent.as_u32()),
                    name: process.name().to_string_lossy().into_owned(),
                },
            )
        })
        .collect())
}

/// Walks up from `pid` while the parent is itself a `php-fpm`, and returns
/// the last process of that chain. The walk stops at the first parent that is
/// not one, so nothing the app did not launch is ever returned.
pub(super) fn resolve_master(table: &ProcessTable, pid: u32) -> u32 {
    let mut visited = HashSet::from([pid]);
    let mut current = pid;
    while let Some(parent) = table.get(&current).and_then(|entry| entry.parent)
        && table
            .get(&parent)
            .is_some_and(|entry| entry.name == FPM_PROCESS_NAME)
        && visited.insert(parent)
    {
        current = parent;
    }
    current
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(rows: &[(u32, Option<u32>, &str)]) -> ProcessTable {
        rows.iter()
            .map(|&(pid, parent, name)| {
                (
                    pid,
                    ProcessEntry {
                        parent,
                        name: name.to_string(),
                    },
                )
            })
            .collect()
    }

    #[test]
    fn the_snapshot_lists_this_process_under_its_parent() {
        let table = snapshot().expect("the process table is readable");

        let me = table
            .get(&std::process::id())
            .expect("the test process is in the live table");
        let parent = me.parent.expect("the test process has a parent");
        assert!(!me.name.is_empty());
        assert!(table.contains_key(&parent));
    }

    #[test]
    fn a_worker_resolves_to_its_master() {
        let table = table(&[
            (1, None, "systemd"),
            (37136, Some(1), "php-fpm"),
            (37139, Some(37136), "php-fpm"),
        ]);

        assert_eq!(resolve_master(&table, 37139), 37136);
    }

    #[test]
    fn the_master_resolves_to_itself() {
        let table = table(&[
            (1, None, "systemd"),
            (37136, Some(1), "php-fpm"),
            (37139, Some(37136), "php-fpm"),
        ]);

        assert_eq!(resolve_master(&table, 37136), 37136);
    }

    #[test]
    fn a_parent_that_is_not_php_fpm_stops_the_walk() {
        let table = table(&[
            (1, None, "launchd"),
            (500, Some(1), "fadogen"),
            (600, Some(500), "php-fpm"),
            (601, Some(600), "php-fpm"),
        ]);

        assert_eq!(resolve_master(&table, 601), 600);
    }

    #[test]
    fn a_name_that_only_contains_php_fpm_stops_the_walk() {
        let table = table(&[
            (700, Some(1), "php-fpm-wrapper"),
            (701, Some(700), "php-fpm"),
        ]);

        assert_eq!(resolve_master(&table, 701), 701);
    }

    #[test]
    fn a_cycle_does_not_loop() {
        let table = table(&[
            (10, Some(12), "php-fpm"),
            (11, Some(10), "php-fpm"),
            (12, Some(11), "php-fpm"),
        ]);

        // Every process of the cycle is visited once, and the walk ends on
        // the last one reached before it would revisit its start.
        assert_eq!(resolve_master(&table, 11), 12);
    }

    #[test]
    fn a_process_that_is_its_own_parent_does_not_loop() {
        let table = table(&[(20, Some(20), "php-fpm")]);

        assert_eq!(resolve_master(&table, 20), 20);
    }

    #[test]
    fn an_absent_parent_stops_the_walk() {
        let table = table(&[(31, Some(30), "php-fpm")]);

        assert_eq!(resolve_master(&table, 31), 31);
    }

    #[test]
    fn an_absent_process_resolves_to_itself() {
        assert_eq!(resolve_master(&ProcessTable::new(), 42), 42);
    }
}
