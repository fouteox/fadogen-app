//! Quadlet rendering: turns a Unit model into the text of a `.container`,
//! `.pod`, `.network` or `.volume` file.
//!
//! Only directives documented in `podman-systemd.unit(5)` for Podman 5.4 are
//! ever emitted (ADR 0004). Each section is written only when it has at least
//! one directive, except the type section (`[Container]`, `[Pod]`,
//! `[Network]`, `[Volume]`) that identifies the file and is always present.

use std::net::IpAddr;

use super::model::{
    ContainerUnit, EnvVar, InstallTarget, NetworkUnit, PodNetwork, PodUnit, PublishedPort,
    RestartPolicy, SecretMount, Unit, VolumeMount, VolumeSource, VolumeUnit,
};

/// A Unit that Quadlet can read from a file.
pub trait Quadlet {
    /// File name, extension included, under the Quadlet directory.
    fn file_name(&self) -> String;

    /// The systemd service the Quadlet generator derives from the file:
    /// `<name>.service` for a container, `<name>-pod.service` for a pod,
    /// `<name>-network.service` / `<name>-volume.service` for the resources.
    fn service_name(&self) -> String;

    /// Full text of the file.
    fn render(&self) -> String;
}

/// The `Key=Value` lines of one `[Section]`.
#[derive(Default)]
struct Section {
    lines: Vec<String>,
}

impl Section {
    fn push(&mut self, key: &str, value: &str) {
        // The generated service re-reads these values: systemd expands
        // %-specifiers in unit file values (`%o` becomes the OS id, verified
        // on the Machine), and it expands `$VAR` on the generated ExecStart
        // line, which Quadlet builds from them without escaping dollars
        // (charNeedEscape, parser/split.go, Podman 5.4). A literal percent
        // must travel as `%%` and a literal dollar as `$$`; Fadogen never emits
        // deliberate specifiers or variable references.
        self.lines.push(format!(
            "{key}={}",
            value.replace('%', "%%").replace('$', "$$")
        ));
    }

    fn push_opt(&mut self, key: &str, value: Option<&str>) {
        if let Some(value) = value {
            self.push(key, value);
        }
    }

    fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

/// Whether an empty section is still written.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Presence {
    /// Written only when it holds at least one directive.
    WhenFilled,
    /// Always written: the type section that identifies the file.
    Always,
}

/// Joins sections in the given order, one blank line between sections,
/// every line terminated by `\n`.
fn render_file(sections: &[(&str, &Section, Presence)]) -> String {
    let mut out = String::new();
    for (name, section, presence) in sections {
        if section.is_empty() && *presence == Presence::WhenFilled {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(name);
        out.push('\n');
        for line in &section.lines {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn unit_section(description: Option<&str>) -> Section {
    let mut section = Section::default();
    section.push_opt("Description", description);
    section
}

/// Renders a `.network` or `.volume` file: an optional `[Unit]` description
/// and the type section holding the optional Podman resource name.
fn render_resource(
    description: Option<&str>,
    section_name: &str,
    name_key: &str,
    resource_name: Option<&str>,
) -> String {
    let unit = unit_section(description);
    let mut resource = Section::default();
    resource.push_opt(name_key, resource_name);
    render_file(&[
        ("[Unit]", &unit, Presence::WhenFilled),
        (section_name, &resource, Presence::Always),
    ])
}

/// Whether a character forces a word into double quotes for systemd's
/// splitter: whitespace and quoting characters, plus control characters,
/// which can only travel as C escapes inside quotes.
fn needs_quoting(c: char) -> bool {
    c.is_whitespace() || c.is_control() || c == '"' || c == '\'' || c == '\\'
}

/// Escapes one character into a double-quoted systemd word: `\` and `"` are
/// backslash-escaped, control characters become C escapes, emitted raw they
/// would split the directive across physical lines, and systemd C-unescapes
/// them back inside double quotes, so the round trip restores the value.
fn push_quoted_char(out: &mut String, c: char) {
    match c {
        '"' | '\\' => {
            out.push('\\');
            out.push(c);
        }
        '\n' => out.push_str("\\n"),
        '\r' => out.push_str("\\r"),
        '\t' => out.push_str("\\t"),
        // Every other control character (ASCII and C1, all below 0x100).
        c if c.is_control() => {
            use std::fmt::Write;
            let _ = write!(out, "\\x{:02x}", c as u32);
        }
        c => out.push(c),
    }
}

/// Quotes one word of a command line (`Exec=`) the way systemd's splitter
/// reads it back: bare words pass through, anything else is double-quoted
/// through [`push_quoted_char`].
pub(crate) fn quote_word(value: &str) -> String {
    if !value.is_empty() && !value.chars().any(needs_quoting) {
        return value.to_string();
    }
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('"');
    for c in value.chars() {
        push_quoted_char(&mut quoted, c);
    }
    quoted.push('"');
    quoted
}

/// Quotes a `KEY=VALUE` assignment the way systemd's `Environment=` expects:
/// bare words pass through, anything else is double-quoted through
/// [`push_quoted_char`]. Quadlet splits the value with the same unquote +
/// C-unescape rules as systemd, so a raw backslash would be interpreted even
/// outside quotes.
fn environment_assignment(env: &EnvVar) -> String {
    let assignment = format!("{}={}", env.key, env.value);
    if !assignment.chars().any(needs_quoting) {
        return assignment;
    }
    let mut quoted = String::with_capacity(assignment.len() + 2);
    quoted.push('"');
    for c in assignment.chars() {
        push_quoted_char(&mut quoted, c);
    }
    quoted.push('"');
    quoted
}

fn publish_port(port: &PublishedPort) -> String {
    match port.host_ip {
        // Podman's publish syntax requires brackets around an IPv6 address,
        // as in `[::1]:8080:80`.
        Some(ip @ IpAddr::V6(_)) => format!("[{ip}]:{}:{}", port.host_port, port.container_port),
        Some(ip) => format!("{ip}:{}:{}", port.host_port, port.container_port),
        None => format!("{}:{}", port.host_port, port.container_port),
    }
}

/// The `Network=` value of a pod. The generator resolves a name ending in
/// `.network` or `.container` to the Unit of that file and passes any other
/// value on to `podman pod create --network` as it is.
fn pod_network(network: &PodNetwork) -> String {
    match network {
        PodNetwork::Unit(name) => format!("{name}.network"),
        PodNetwork::Verbatim(value) => value.clone(),
    }
}

fn volume(mount: &VolumeMount) -> String {
    let source = match &mount.source {
        // Quadlet reads `Volume=` as one raw value (no word splitting), so a
        // path with spaces goes through unquoted.
        VolumeSource::HostPath(path) => path.to_string_lossy().into_owned(),
        VolumeSource::Unit(name) => format!("{name}.volume"),
    };
    // Podman reads the options as one comma-separated list.
    let relabel = mount.relabel.map(|relabel| relabel.to_string());
    let options: Vec<&str> = mount
        .read_only
        .then_some("ro")
        .into_iter()
        .chain(relabel.as_deref())
        .collect();
    if options.is_empty() {
        format!("{source}:{}", mount.target)
    } else {
        format!("{source}:{}:{}", mount.target, options.join(","))
    }
}

/// The `Secret=` value of a secret mounted as a file. Quadlet hands each
/// word to `podman run --secret`, which reads the options at commas.
fn secret(mount: &SecretMount) -> String {
    debug_assert!(
        !mount
            .target
            .contains(|c: char| c == ',' || c.is_whitespace()),
        "a secret target holds neither a comma nor whitespace"
    );
    format!("{},type=mount,target={}", mount.secret.name, mount.target)
}

fn restart(policy: RestartPolicy) -> &'static str {
    match policy {
        RestartPolicy::Always => "always",
        #[cfg(test)]
        RestartPolicy::OnFailure => "on-failure",
    }
}

fn wanted_by(target: InstallTarget) -> &'static str {
    match target {
        InstallTarget::Default => "default.target",
    }
}

impl Quadlet for ContainerUnit {
    fn file_name(&self) -> String {
        format!("{}.container", self.name)
    }

    fn service_name(&self) -> String {
        container_service_name(&self.name)
    }

    fn render(&self) -> String {
        // A pod member shares the pod's network namespace: Podman rejects
        // `--publish` and `--network` on such a container, so ports and
        // networks belong on the pod Unit (ADR 0013).
        debug_assert!(
            self.pod.is_none() || (self.ports.is_empty() && self.networks.is_empty()),
            "pod member {} must not publish ports or join networks",
            self.name
        );

        let unit = unit_section(self.description.as_deref());

        let mut container = Section::default();
        container.push("Image", &self.image.reference());
        container.push_opt("ContainerName", self.container_name.as_deref());
        if let Some(pod) = &self.pod {
            container.push("Pod", &format!("{pod}.pod"));
        }
        container.push_opt("WorkingDir", self.working_dir.as_deref());
        container.push_opt("Exec", self.exec.as_deref());
        container.push_opt("User", self.user.map(|user| user.to_string()).as_deref());
        for env in &self.environment {
            container.push("Environment", &environment_assignment(env));
        }
        for network in &self.networks {
            container.push("Network", &format!("{network}.network"));
        }
        for port in &self.ports {
            container.push("PublishPort", &publish_port(port));
        }
        for mount in &self.volumes {
            container.push("Volume", &volume(mount));
        }
        for mount in &self.secrets {
            container.push("Secret", &secret(mount));
        }

        let mut service = Section::default();
        service.push_opt("Restart", self.restart.map(restart));
        if let Some(seconds) = self.start_timeout_seconds {
            service.push("TimeoutStartSec", &seconds.to_string());
        }
        if let Some(seconds) = self.stop_timeout_seconds {
            service.push("TimeoutStopSec", &seconds.to_string());
        }

        let mut install = Section::default();
        install.push_opt("WantedBy", self.install.map(wanted_by));

        render_file(&[
            ("[Unit]", &unit, Presence::WhenFilled),
            ("[Container]", &container, Presence::Always),
            ("[Service]", &service, Presence::WhenFilled),
            ("[Install]", &install, Presence::WhenFilled),
        ])
    }
}

impl Quadlet for PodUnit {
    fn file_name(&self) -> String {
        format!("{}.pod", self.name)
    }

    fn service_name(&self) -> String {
        pod_service_name(&self.name)
    }

    fn render(&self) -> String {
        let unit = unit_section(self.description.as_deref());

        let mut pod = Section::default();
        pod.push_opt("PodName", self.pod_name.as_deref());
        for network in &self.networks {
            pod.push("Network", &pod_network(network));
        }
        for port in &self.ports {
            pod.push("PublishPort", &publish_port(port));
        }

        // The generator copies a `.pod` file's `[Service]` section into the
        // generated service and writes no `TimeoutStartSec=` of its own
        // (ConvertPod, pkg/systemd/quadlet/quadlet.go, Podman 5.4.0).
        let mut service = Section::default();
        if let Some(seconds) = self.start_timeout_seconds {
            service.push("TimeoutStartSec", &seconds.to_string());
        }

        let mut install = Section::default();
        install.push_opt("WantedBy", self.install.map(wanted_by));

        let rendered = render_file(&[
            ("[Unit]", &unit, Presence::WhenFilled),
            ("[Pod]", &pod, Presence::Always),
            ("[Service]", &service, Presence::WhenFilled),
            ("[Install]", &install, Presence::WhenFilled),
        ]);
        // The owning project's persistent identity, as an inert comment
        // systemd ignores: the reference reader arbitrates reused slugs by
        // this line (ADR 0017, review of PR #63).
        match &self.identity {
            Some(identity) => format!("# FadogenProject={identity}\n{rendered}"),
            None => rendered,
        }
    }
}

impl Quadlet for NetworkUnit {
    fn file_name(&self) -> String {
        format!("{}.network", self.name)
    }

    fn service_name(&self) -> String {
        format!("{}-network.service", self.name)
    }

    fn render(&self) -> String {
        let unit = unit_section(self.description.as_deref());
        let mut network = Section::default();
        network.push_opt("NetworkName", self.network_name.as_deref());
        for (key, value) in &self.options {
            network.push("Options", &format!("{key}={value}"));
        }
        render_file(&[
            ("[Unit]", &unit, Presence::WhenFilled),
            ("[Network]", &network, Presence::Always),
        ])
    }
}

impl Quadlet for VolumeUnit {
    fn file_name(&self) -> String {
        format!("{}.volume", self.name)
    }

    fn service_name(&self) -> String {
        format!("{}-volume.service", self.name)
    }

    fn render(&self) -> String {
        render_resource(
            self.description.as_deref(),
            "[Volume]",
            "VolumeName",
            self.volume_name.as_deref(),
        )
    }
}

impl Unit {
    fn as_quadlet(&self) -> &dyn Quadlet {
        match self {
            Self::Container(unit) => unit,
            Self::Network(unit) => unit,
            Self::Volume(unit) => unit,
            Self::Pod(unit) => unit,
        }
    }
}

impl Quadlet for Unit {
    fn file_name(&self) -> String {
        self.as_quadlet().file_name()
    }

    fn service_name(&self) -> String {
        self.as_quadlet().service_name()
    }

    fn render(&self) -> String {
        self.as_quadlet().render()
    }
}

/// The service the Quadlet generator derives from a container Unit name.
/// Named on its own so the observation of a DEPOSITED `.container`, which
/// needs a service and nothing else, no image and no environment, derives
/// it by the very rule [`Quadlet::service_name`] uses.
pub fn container_service_name(unit_name: &str) -> String {
    format!("{unit_name}.service")
}

/// The service the Quadlet generator derives from a pod Unit name: the
/// generator suffixes it, so a pod's service is never its file's stem.
pub fn pod_service_name(unit_name: &str) -> String {
    format!("{unit_name}-pod.service")
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::units::model::{
        ContainerUser, EnvVar, MountRelabel, PinnedImage, PodmanSecret, PublishedPort, VolumeMount,
    };
    use std::net::{IpAddr, Ipv4Addr};

    #[test]
    fn a_unit_name_derives_the_same_service_as_its_model() {
        // What observes a deposited file has only its name; the service it
        // derives must be the one the model would have given.
        let container: Unit =
            ContainerUnit::new("fadogen-app-php", PinnedImage::new("img", "1")).into();
        assert_eq!(
            container_service_name("fadogen-app-php"),
            container.service_name()
        );
        let pod: Unit = PodUnit::new("fadogen-app").into();
        assert_eq!(pod_service_name("fadogen-app"), pod.service_name());
    }

    fn image() -> PinnedImage {
        PinnedImage::new("docker.io/library/redis", "7.4.2")
    }

    #[test]
    fn file_names_carry_the_quadlet_extension() {
        assert_eq!(
            ContainerUnit::new("cache", image()).file_name(),
            "cache.container"
        );
        assert_eq!(NetworkUnit::new("fadogen").file_name(), "fadogen.network");
        assert_eq!(VolumeUnit::new("data").file_name(), "data.volume");
        assert_eq!(PodUnit::new("web").file_name(), "web.pod");
    }

    #[test]
    fn service_names_follow_the_quadlet_generator() {
        assert_eq!(
            ContainerUnit::new("cache", image()).service_name(),
            "cache.service"
        );
        assert_eq!(
            NetworkUnit::new("fadogen").service_name(),
            "fadogen-network.service"
        );
        assert_eq!(
            VolumeUnit::new("data").service_name(),
            "data-volume.service"
        );
        assert_eq!(PodUnit::new("web").service_name(), "web-pod.service");
    }

    #[test]
    fn minimal_container_emits_only_the_image() {
        let unit = ContainerUnit::new("cache", image());
        assert_eq!(
            unit.render(),
            "[Container]\nImage=docker.io/library/redis:7.4.2\n"
        );
    }

    #[test]
    fn full_container_emits_every_section_in_systemd_order() {
        let mut unit = ContainerUnit::new("cache", image());
        unit.description = Some("Cache".into());
        unit.container_name = Some("fadogen-cache".into());
        unit.environment = vec![EnvVar::new("A", "1"), EnvVar::new("B", "2")];
        unit.networks = vec!["fadogen".into(), "other".into()];
        unit.ports = vec![
            PublishedPort::loopback_to(6379, 6379),
            PublishedPort {
                host_ip: None,
                host_port: 16379,
                container_port: 6379,
            },
        ];
        unit.volumes = vec![
            VolumeMount::host_path("/srv/cache", "/data"),
            VolumeMount::unit("cache-conf", "/etc/redis"),
        ];
        unit.restart = Some(RestartPolicy::Always);
        unit.install = Some(InstallTarget::Default);

        let expected = "\
[Unit]
Description=Cache

[Container]
Image=docker.io/library/redis:7.4.2
ContainerName=fadogen-cache
Environment=A=1
Environment=B=2
Network=fadogen.network
Network=other.network
PublishPort=127.0.0.1:6379:6379
PublishPort=16379:6379
Volume=/srv/cache:/data
Volume=cache-conf.volume:/etc/redis

[Service]
Restart=always

[Install]
WantedBy=default.target
";
        assert_eq!(unit.render(), expected);
    }

    #[test]
    fn container_in_a_pod_references_the_pod_file() {
        let mut unit = ContainerUnit::new("php", image());
        unit.pod = Some("web".into());
        assert_eq!(
            unit.render(),
            "[Container]\nImage=docker.io/library/redis:7.4.2\nPod=web.pod\n"
        );
    }

    #[test]
    fn container_exec_overrides_the_image_command() {
        // Quadlet's Exec= replaces the image CMD (the args after the
        // entrypoint), the only way to pass `--port` to redis-server.
        let mut unit = ContainerUnit::new("cache", image());
        unit.exec = Some("redis-server --port 6380".into());
        assert!(unit.render().contains("Exec=redis-server --port 6380\n"));
    }

    #[test]
    fn container_user_renders_as_uid_and_gid() {
        // One `User=` line in Podman's `uid:gid` form, and none at all when
        // the image default is kept.
        let mut unit = ContainerUnit::new("app", image());
        assert!(!unit.render().contains("User="));
        unit.user = Some(ContainerUser::ROOT);
        assert!(unit.render().contains("\nUser=0:0\n"));
    }

    #[test]
    fn restart_on_failure_is_rendered_with_systemd_spelling() {
        let mut unit = ContainerUnit::new("cache", image());
        unit.restart = Some(RestartPolicy::OnFailure);
        assert!(unit.render().contains("[Service]\nRestart=on-failure\n"));
    }

    #[test]
    fn container_lifecycle_bounds_render_in_the_service_section() {
        let mut unit = ContainerUnit::new("cache", image());
        unit.start_timeout_seconds = Some(300);
        unit.stop_timeout_seconds = Some(90);
        assert!(
            unit.render()
                .ends_with("\n[Service]\nTimeoutStartSec=300\nTimeoutStopSec=90\n")
        );
    }

    #[test]
    fn loopback_port_can_map_a_host_port_to_a_different_container_port() {
        let mut unit = ContainerUnit::new("web", image());
        unit.ports = vec![PublishedPort::loopback_to(8080, 80)];
        assert!(unit.render().contains("PublishPort=127.0.0.1:8080:80\n"));
    }

    #[test]
    fn published_port_on_a_specific_interface_keeps_the_ip() {
        let mut unit = ContainerUnit::new("cache", image());
        unit.ports = vec![PublishedPort {
            host_ip: Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10))),
            host_port: 80,
            container_port: 8080,
        }];
        assert!(unit.render().contains("PublishPort=192.168.1.10:80:8080\n"));
    }

    #[test]
    fn host_path_with_spaces_is_emitted_raw_because_quadlet_does_not_split_volume() {
        let mut unit = ContainerUnit::new("mail", image());
        unit.volumes = vec![VolumeMount::host_path(
            "/Users/dev/Library/Application Support/fadogen/data",
            "/data",
        )];
        assert!(
            unit.render()
                .contains("Volume=/Users/dev/Library/Application Support/fadogen/data:/data\n")
        );
    }

    #[test]
    fn read_only_mount_appends_the_ro_option() {
        let mut unit = ContainerUnit::new("cache", image());
        let mut mount = VolumeMount::host_path("/srv/conf", "/etc/redis");
        mount.read_only = true;
        unit.volumes = vec![mount];
        assert!(unit.render().contains("Volume=/srv/conf:/etc/redis:ro\n"));
    }

    #[test]
    fn relabeled_mount_appends_the_z_option() {
        let mut unit = ContainerUnit::new("app", image());
        let mut mount = VolumeMount::host_path("/home/dev/app", "/home/dev/app");
        mount.relabel = Some(MountRelabel::Shared);
        unit.volumes = vec![mount];
        assert!(
            unit.render()
                .contains("Volume=/home/dev/app:/home/dev/app:z\n")
        );
    }

    #[test]
    fn mount_options_compose_as_one_comma_separated_list() {
        // podman-run(1): "The OPTIONS is a comma-separated list".
        let mut unit = ContainerUnit::new("cache", image());
        let mut mount = VolumeMount::host_path("/srv/conf", "/etc/redis");
        mount.read_only = true;
        mount.relabel = Some(MountRelabel::Shared);
        unit.volumes = vec![mount];
        assert!(unit.render().contains("Volume=/srv/conf:/etc/redis:ro,z\n"));
    }

    #[test]
    fn a_secret_mounts_as_a_file_at_its_target() {
        let mut unit = ContainerUnit::new("app", image());
        unit.secrets = vec![SecretMount {
            secret: PodmanSecret::content_addressed("conf", "a = 1\n"),
            target: "/etc/app/conf.toml".into(),
        }];
        let name = &unit.secrets[0].secret.name;
        assert!(unit.render().contains(&format!(
            "Secret={name},type=mount,target=/etc/app/conf.toml\n"
        )));
    }

    #[test]
    fn a_secret_is_named_after_its_content() {
        let first = PodmanSecret::content_addressed("conf", "a = 1\n");
        assert_eq!(first, PodmanSecret::content_addressed("conf", "a = 1\n"));
        assert_ne!(
            first.name,
            PodmanSecret::content_addressed("conf", "a = 2\n").name
        );
        // sha256("a = 1\n"), first 16 hexadecimal digits.
        assert_eq!(first.name, "conf-cb78bd8a17f7b751");
        assert_eq!(first.content, "a = 1\n");
    }

    #[test]
    fn environment_values_with_whitespace_or_quotes_are_quoted_and_escaped() {
        // Quadlet splits `Environment=` like systemd does (word split, unquote,
        // C unescape), so anything beyond a bare word must be protected.
        let mut unit = ContainerUnit::new("app", image());
        unit.environment = vec![
            EnvVar::new("PLAIN", "/data/app.db"),
            EnvVar::new("SPACED", "hello world"),
            EnvVar::new("QUOTED", r#"say "hi""#),
            EnvVar::new("SLASHED", r"C:\path"),
            EnvVar::new("APOS", "it's"),
            EnvVar::new("EMPTY", ""),
        ];
        let rendered = unit.render();
        assert!(rendered.contains("Environment=PLAIN=/data/app.db\n"));
        assert!(rendered.contains("Environment=\"SPACED=hello world\"\n"));
        assert!(rendered.contains("Environment=\"QUOTED=say \\\"hi\\\"\"\n"));
        assert!(rendered.contains("Environment=\"SLASHED=C:\\\\path\"\n"));
        assert!(rendered.contains("Environment=\"APOS=it's\"\n"));
        assert!(rendered.contains("Environment=EMPTY=\n"));
    }

    #[test]
    fn minimal_network_emits_an_empty_network_section() {
        assert_eq!(NetworkUnit::new("fadogen").render(), "[Network]\n");
    }

    #[test]
    fn network_with_name_and_description() {
        let mut unit = NetworkUnit::new("fadogen");
        unit.description = Some("Fadogen network".into());
        unit.network_name = Some("fadogen".into());
        assert_eq!(
            unit.render(),
            "[Unit]\nDescription=Fadogen network\n\n[Network]\nNetworkName=fadogen\n"
        );
    }

    #[test]
    fn minimal_pod_emits_an_empty_pod_section() {
        assert_eq!(PodUnit::new("web").render(), "[Pod]\n");
    }

    #[test]
    fn pod_with_name_description_and_ports_renders_as_expected() {
        // Ports are published at the pod level: the containers share the pod's
        // network namespace (ADR 0013).
        let mut unit = PodUnit::new("web");
        unit.description = Some("Project web".into());
        unit.pod_name = Some("fadogen-web".into());
        unit.ports = vec![PublishedPort::loopback_to(8080, 80)];
        assert_eq!(
            unit.render(),
            "[Unit]\nDescription=Project web\n\n[Pod]\nPodName=fadogen-web\nPublishPort=127.0.0.1:8080:80\n"
        );
    }

    #[test]
    fn pod_joins_networks_and_installs_into_a_target() {
        // Networks attach at the pod level like ports, and the [Install]
        // section is what `systemctl --user enable` consumes (ADR 0017).
        let mut unit = PodUnit::new("web");
        unit.networks = vec![PodNetwork::Unit("fadogen".into())];
        unit.install = Some(InstallTarget::Default);
        assert_eq!(
            unit.render(),
            "[Pod]\nNetwork=fadogen.network\n\n[Install]\nWantedBy=default.target\n"
        );
    }

    #[test]
    fn pod_start_bound_renders_in_a_service_section_before_install() {
        let mut unit = PodUnit::new("web");
        unit.start_timeout_seconds = Some(90);
        unit.install = Some(InstallTarget::Default);
        assert_eq!(
            unit.render(),
            "[Pod]\n\n[Service]\nTimeoutStartSec=90\n\n[Install]\nWantedBy=default.target\n"
        );
    }

    #[test]
    fn a_pod_network_written_as_is_takes_no_unit_suffix() {
        // The generator only resolves a name ending in `.network` or
        // `.container` and hands any other value to `--network` untouched,
        // which is how a pod carries its own pasta mapping (ADR 0025).
        let mut unit = PodUnit::new("web");
        unit.networks = vec![PodNetwork::Verbatim(
            "pasta:--map-host-loopback,169.254.1.3".into(),
        )];
        assert_eq!(
            unit.render(),
            "[Pod]\nNetwork=pasta:--map-host-loopback,169.254.1.3\n"
        );
    }

    #[test]
    fn control_characters_travel_as_c_escapes_in_environment_values() {
        // A decoded `.env` escape (`\n` in a double-quoted value) reaches
        // the renderer as a real control character; emitted raw it would
        // split the directive across physical lines and break the file.
        // systemd C-unescapes inside double quotes, so the round trip
        // restores the exact value in the container.
        let mut unit = ContainerUnit::new("app", image());
        unit.environment = vec![
            EnvVar::new("MULTI", "a\nb"),
            EnvVar::new("TABBED", "a\tb"),
            EnvVar::new("BELL", "a\u{0007}b"),
        ];
        let rendered = unit.render();
        assert!(rendered.contains("Environment=\"MULTI=a\\nb\"\n"));
        assert!(rendered.contains("Environment=\"TABBED=a\\tb\"\n"));
        assert!(rendered.contains("Environment=\"BELL=a\\x07b\"\n"));
    }

    #[test]
    fn dollar_signs_travel_as_double_dollar_variable_escapes() {
        // Quadlet copies values onto the generated service's ExecStart line
        // without escaping `$` (charNeedEscape, parser/split.go v5.4.0),
        // and systemd expands `$VAR` there at launch, an unset variable
        // silently truncates a credential. A literal dollar must travel as
        // `$$`, exactly like the `%` specifiers.
        let mut unit = ContainerUnit::new("cache", image());
        unit.environment = vec![EnvVar::new("PW", "pa$word")];
        unit.exec = Some("redis-server --requirepass pa$word".into());
        unit.volumes = vec![VolumeMount::host_path("/data/$ver", "/data")];
        let rendered = unit.render();
        assert!(rendered.contains("Environment=PW=pa$$word\n"));
        assert!(rendered.contains("Exec=redis-server --requirepass pa$$word\n"));
        assert!(rendered.contains("Volume=/data/$$ver:/data\n"));
    }

    #[test]
    fn percent_signs_travel_as_double_percent_specifier_escapes() {
        // systemd expands %-specifiers in unit file values (a live probe
        // turned `50%off` into `50fedoraff` through `%o`): a literal percent
        // must be emitted as `%%`.
        let mut unit = ContainerUnit::new("cache", image());
        unit.environment = vec![EnvVar::new("DISCOUNT", "50%off")];
        unit.volumes = vec![VolumeMount::host_path("/data/100%free", "/data")];
        let rendered = unit.render();
        assert!(rendered.contains("Environment=DISCOUNT=50%%off\n"));
        assert!(rendered.contains("Volume=/data/100%%free:/data\n"));
    }

    #[test]
    fn published_port_on_an_ipv6_interface_is_bracketed() {
        let mut unit = PodUnit::new("web");
        unit.ports = vec![PublishedPort {
            host_ip: Some(IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)),
            host_port: 8080,
            container_port: 80,
        }];
        assert!(unit.render().contains("PublishPort=[::1]:8080:80\n"));
    }

    #[test]
    #[should_panic(expected = "must not publish ports or join networks")]
    fn pod_member_publishing_a_port_is_rejected_in_debug() {
        let mut member = ContainerUnit::new("web-php", image());
        member.pod = Some("web".into());
        member.ports = vec![PublishedPort::loopback_to(8080, 8080)];
        member.render();
    }

    #[test]
    fn minimal_volume_emits_an_empty_volume_section() {
        assert_eq!(VolumeUnit::new("data").render(), "[Volume]\n");
    }

    #[test]
    fn volume_with_name_and_description() {
        let mut unit = VolumeUnit::new("data");
        unit.description = Some("Project data".into());
        unit.volume_name = Some("fadogen-data".into());
        assert_eq!(
            unit.render(),
            "[Unit]\nDescription=Project data\n\n[Volume]\nVolumeName=fadogen-data\n"
        );
    }

    #[test]
    fn unit_enum_delegates_to_its_variant() {
        let network: Unit = NetworkUnit::new("fadogen").into();
        assert_eq!(network.file_name(), "fadogen.network");
        assert_eq!(network.render(), "[Network]\n");

        let volume: Unit = VolumeUnit::new("data").into();
        assert_eq!(volume.file_name(), "data.volume");

        let container: Unit = ContainerUnit::new("cache", image()).into();
        assert_eq!(container.file_name(), "cache.container");

        let pod: Unit = PodUnit::new("web").into();
        assert_eq!(pod.file_name(), "web.pod");
        assert_eq!(pod.service_name(), "web-pod.service");
        assert_eq!(pod.render(), "[Pod]\n");
    }
}
