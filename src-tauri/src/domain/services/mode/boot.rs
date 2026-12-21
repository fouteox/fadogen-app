//! The boot gestures a launch owes the switched-on pods (ADR 0017).
//!
//! The app never starts a pod of its own at launch: systemd brings the
//! switched-on ones back at the boot of wherever the Engine lives. The one
//! exception belongs to the Machine. A Machine that booted during the launch,
//! or that runs with a Quadlet directory holding no Fadogen file at all, a
//! recreated VM, booted with nothing to start, and the redeposit's
//! daemon-reload never starts anything either: the app then runs that boot
//! once on systemd's behalf.
//!
//! A host on [`Channel::Local`] has no such exception. Its own boot, through
//! the linger, brings the switched-on pods back, and an empty directory there
//! says nothing of a boot the app would have to replay.

use std::collections::{HashMap, HashSet};

use crate::domain::services::error::Result;
use crate::domain::units::catalog;
use crate::domain::units::quadlet::Quadlet;
use crate::infra::podman::{Channel, PodmanPort};

use super::projects::ProjectPod;
use super::units;

/// What a launch drives for a pod its boot could not bring up whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootGesture {
    /// A complete pod on a Machine the app itself booted: `start`, a no-op
    /// where systemd already started it.
    Start,
    /// A pod whose deposit was incomplete at boot: an active but incomplete
    /// service reloads nothing on `start`, only a restart picks the
    /// redeposited files up.
    Restart,
}

impl BootGesture {
    /// Drives this gesture on the service of `pod`.
    pub async fn drive(self, podman: &impl PodmanPort, pod: &ProjectPod) -> Result<()> {
        let service = pod.pod_service();
        let services = std::slice::from_ref(&service);
        match self {
            Self::Start => units::start_services(podman, services).await,
            Self::Restart => units::restart_services(podman, services).await,
        }
    }
}

/// What the Quadlet inventory read before the redeposit decides.
#[derive(Debug)]
pub struct BootPlan<'a> {
    /// Whether the directory held no Fadogen file at all on a Machine: a
    /// recreated VM, whose volumes and database receipts are gone with it.
    pub virgin_machine: bool,
    /// The gestures owed, by pod slug.
    pub gestures: HashMap<String, BootGesture>,
    /// The switched-on pods whose deposit is incomplete with no evidence of
    /// a missed boot: only one observed running is recycled onto the
    /// redeposited files, a stopped one keeps its manual stop.
    pub incomplete: Vec<&'a ProjectPod>,
}

/// Plans the boot gestures of a launch from the `remote` listing of the
/// Quadlet directory, read before the redeposit fills it.
///
/// A directory is virgin when it holds NO Fadogen file, static catalog and
/// project Units alike, judged from the listing and not from the expected
/// set: a stale member, an orphan residue or the Units of a project the
/// resolution skipped are Fadogen files too, and a directory that kept some
/// of them is damaged, not recreated.
pub fn plan<'a>(
    channel: Channel,
    machine_booted: bool,
    remote: &HashSet<String>,
    resolved: &'a [ProjectPod],
) -> BootPlan<'a> {
    // Both pieces of boot evidence speak of a Machine: a host that has none
    // holds neither, whatever its directory looks like.
    let has_machine = channel == Channel::Machine;
    let machine_booted = has_machine && machine_booted;
    let static_names: HashSet<String> = units::delivered_units_on(channel)
        .iter()
        .map(Quadlet::file_name)
        .collect();
    let virgin_machine = has_machine
        && remote.iter().all(|file| {
            !static_names.contains(file) && catalog::project_slug_of_file(file).is_none()
        });
    let boot_missed = machine_booted || virgin_machine;
    // Where every pod declares Network=fadogen.network, a boot without the
    // shared network file could not bring ANY pod up, however complete the
    // pod's own files were.
    let network_missing = units::shared_network(channel)
        .is_some_and(|network| !remote.contains(&network.file_name()));

    let mut gestures = HashMap::new();
    let mut incomplete = Vec::new();
    for pod in resolved.iter().filter(|pod| pod.enabled) {
        let pod_incomplete = network_missing
            || pod
                .units()
                .iter()
                .any(|unit| !remote.contains(&unit.file_name()));
        if pod_incomplete {
            if boot_missed {
                gestures.insert(pod.slug.clone(), BootGesture::Restart);
            } else {
                incomplete.push(pod);
            }
        } else if machine_booted {
            gestures.insert(pod.slug.clone(), BootGesture::Start);
        }
    }
    BootPlan {
        virgin_machine,
        gestures,
        incomplete,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::services::php::model::PhpConfig;
    use crate::domain::units::model::test_tree;

    fn pod(slug: &str, enabled: bool) -> ProjectPod {
        ProjectPod {
            project_id: "ab123456".into(),
            slug: slug.into(),
            path: test_tree(&format!("/tmp/{slug}")),
            mount: crate::domain::services::mode::projects::ProjectMount::resolve(
                crate::domain::services::mode::engine::Platform::current(),
                &test_tree(&format!("/tmp/{slug}")),
                &test_tree(&format!("/tmp/{slug}/public")),
            )
            .unwrap(),
            server: crate::domain::projects::server::ProjectServer::Php,
            php_config: PhpConfig::default(),
            image: catalog::frankenphp_image("8.4").unwrap(),
            container_port: 18080,
            enabled,
            octane: false,
            replayed_off: false,
            volume_key: "ab123456".into(),
            database: None,
            schema_connection: None,
            cache: None,
            typesense: false,
            typesense_member: None,
            s3_endpoint: None,
            garage_member: None,
            reverb: None,
        }
    }

    /// A directory holding the shared network and every Unit of `pods`.
    fn complete_listing(pods: &[ProjectPod]) -> HashSet<String> {
        pods.iter()
            .flat_map(|pod| {
                pod.units()
                    .iter()
                    .map(Quadlet::file_name)
                    .collect::<Vec<_>>()
            })
            .chain([catalog::fadogen_network().file_name()])
            .collect()
    }

    fn handed_over<'a>(plan: &BootPlan<'a>) -> Vec<&'a str> {
        plan.incomplete
            .iter()
            .map(|pod| pod.slug.as_str())
            .collect()
    }

    #[tokio::test]
    async fn each_gesture_drives_its_own_systemctl_verb_on_the_pod_service() {
        use crate::infra::podman::fake::{PodmanCall, ScriptedPodman};
        let alpha = pod("alpha", true);
        for (gesture, verb) in [
            (BootGesture::Start, "start"),
            (BootGesture::Restart, "restart"),
        ] {
            let podman = ScriptedPodman::new().ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                ..Default::default()
            });

            gesture.drive(&podman, &alpha).await.unwrap();

            assert_eq!(
                podman.calls(),
                vec![PodmanCall::ssh(&[
                    "systemctl",
                    "--user",
                    verb,
                    &alpha.pod_service()
                ])]
            );
        }
    }

    #[test]
    fn a_virgin_machine_restarts_every_switched_on_pod() {
        let pods = [pod("alpha", true), pod("beta", false)];
        // A user's own Quadlet is no Fadogen file: the directory is virgin.
        let remote = HashSet::from(["their-own.container".to_string()]);

        let plan = plan(Channel::Machine, false, &remote, &pods);

        assert!(plan.virgin_machine);
        assert_eq!(
            plan.gestures,
            HashMap::from([("alpha".to_string(), BootGesture::Restart)])
        );
        assert!(plan.incomplete.is_empty());
    }

    #[test]
    fn a_virgin_directory_on_a_local_host_starts_nothing() {
        // No Machine was recreated: the host's own boot, through the linger,
        // is what brings a switched-on pod back, and the app replays none.
        // The pod is only handed over for observation, where a running one
        // is recycled onto the redeposited files.
        let pods = [pod("alpha", true)];
        let remote = HashSet::new();

        let plan = plan(Channel::Local, false, &remote, &pods);

        assert!(!plan.virgin_machine);
        assert!(plan.gestures.is_empty());
        assert_eq!(handed_over(&plan), vec!["alpha"]);
    }

    #[test]
    fn a_local_host_owes_no_gesture_even_to_a_caller_claiming_a_boot() {
        let pods = [pod("alpha", true), pod("beta", true)];
        let remote = complete_listing(&pods[..1]);

        let plan = plan(Channel::Local, true, &remote, &pods);

        assert!(plan.gestures.is_empty());
        assert_eq!(handed_over(&plan), vec!["beta"]);
    }

    #[test]
    fn a_machine_the_app_booted_starts_the_complete_pods_and_restarts_the_others() {
        let pods = [pod("alpha", true), pod("beta", true), pod("gamma", false)];
        let remote = complete_listing(&pods[..1]);

        let plan = plan(Channel::Machine, true, &remote, &pods);

        assert!(!plan.virgin_machine);
        assert_eq!(
            plan.gestures,
            HashMap::from([
                ("alpha".to_string(), BootGesture::Start),
                ("beta".to_string(), BootGesture::Restart),
            ])
        );
        assert!(plan.incomplete.is_empty());
    }

    #[test]
    fn a_running_machine_with_a_damaged_directory_only_hands_the_pod_over() {
        // Incomplete but not virgin, on a Machine the app did not boot: the
        // missing file may postdate a deliberate stop.
        let pods = [pod("alpha", true), pod("beta", true)];
        let remote = complete_listing(&pods[..1]);

        let plan = plan(Channel::Machine, false, &remote, &pods);

        assert!(!plan.virgin_machine);
        assert!(plan.gestures.is_empty());
        assert_eq!(handed_over(&plan), vec!["beta"]);
    }

    #[test]
    fn a_local_host_misses_no_shared_network() {
        // Its pods join no network Unit: a directory holding every Unit of
        // a pod is complete without `fadogen.network` (ADR 0025).
        let pods = [pod("alpha", true)];
        let mut remote = complete_listing(&pods);
        remote.remove(&catalog::fadogen_network().file_name());

        let plan = plan(Channel::Local, false, &remote, &pods);

        assert!(plan.gestures.is_empty());
        assert!(plan.incomplete.is_empty());
    }

    #[test]
    fn a_missing_shared_network_makes_every_pod_incomplete() {
        let pods = [pod("alpha", true)];
        let mut remote = complete_listing(&pods);
        remote.remove(&catalog::fadogen_network().file_name());

        let plan = plan(Channel::Machine, true, &remote, &pods);

        assert_eq!(
            plan.gestures,
            HashMap::from([("alpha".to_string(), BootGesture::Restart)])
        );
    }
}
