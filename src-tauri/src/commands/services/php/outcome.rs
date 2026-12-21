/// A persisted migration changes shell resolution on every host. Only
/// projects on the container default need their pod images reconciled.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Migration {
    pub successor: String,
    pub reconcile_pods: bool,
}

impl Migration {
    pub(super) fn detect(removed: &str, current: String, container_default: bool) -> Option<Self> {
        (current != removed).then_some(Self {
            successor: current,
            reconcile_pods: container_default,
        })
    }
}

/// Keep each failed repair visible even when another step fails afterwards.
pub(super) fn repair_failures(
    marker: Result<(), String>,
    projects: Result<(), String>,
) -> Option<String> {
    match (marker, projects) {
        (Ok(()), Ok(())) => None,
        (Err(detail), Ok(())) | (Ok(()), Err(detail)) => Some(detail),
        (Err(marker), Err(projects)) => Some(format!("{marker}; {projects}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_only_shell_still_needs_the_new_default_after_a_partial_removal() {
        let migration = Migration::detect("8.3", "8.4".into(), false).unwrap();
        assert_eq!(migration.successor, "8.4");
        assert!(!migration.reconcile_pods);
    }

    #[test]
    fn a_changed_default_also_redeploys_dependent_pods() {
        assert!(
            Migration::detect("8.3", "8.5".into(), true)
                .unwrap()
                .reconcile_pods
        );
    }

    #[test]
    fn failed_removal_that_did_not_change_the_default_has_no_successor() {
        assert_eq!(Migration::detect("8.3", "8.3".into(), true), None);
    }

    #[test]
    fn a_failed_row_reset_does_not_hide_a_failed_marker_write() {
        let detail = repair_failures(
            Err("marker is read-only".into()),
            Err("database locked".into()),
        )
        .unwrap();
        assert!(detail.contains("marker is read-only"));
        assert!(detail.contains("database locked"));
    }
}
