use super::*;

/// The file whose creation ends every WebSocket probe.
const PROBE_STOP: &str = "qualification/websocket-probe.stop";

/// A WebSocket the bench's probe holds through the production proxy. The probe
/// runs inside the VM, so its timestamps share the proxy's clock.
struct StreamProbe {
    host: &'static str,
    log: String,
}

impl StreamProbe {
    async fn open(ssh: &SshClient, host: &'static str) -> Self {
        let log = format!(
            "qualification/websocket-{host}-{}.log",
            uuid::Uuid::new_v4()
        );
        checked(
            ssh,
            &format!(
                "rm -f {PROBE_STOP}; setsid nohup python3 qualification/websocket-probe.py --host {host} \
                 --root qualification/root.pem --log {log} --stop {PROBE_STOP} \
                 >{log}.err 2>&1 </dev/null & echo started"
            ),
        )
        .await;
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let first = checked(ssh, &format!("head -n 1 {log} 2>/dev/null || true")).await;
                if first.contains(r#""open""#) {
                    break;
                }
                assert!(
                    !first.contains(r#""refused""#),
                    "the proxy refused the WebSocket: {first}"
                );
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        })
        .await
        .expect("the WebSocket probe must open");
        Self { host, log }
    }

    /// The probe's final event, once every probe has been asked to stop.
    async fn outcome(&self, ssh: &SshClient) -> serde_json::Value {
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let last = checked(ssh, &format!("tail -n 1 {}", self.log)).await;
                let event: serde_json::Value = serde_json::from_str(&last).unwrap();
                if event["event"] != "open" {
                    break event;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        })
        .await
        .expect("the WebSocket probe must end")
    }
}

/// The VM's wall clock, in seconds.
async fn vm_clock(ssh: &SshClient) -> f64 {
    checked(ssh, "date +%s.%N").await.parse().unwrap()
}

/// When the proxy received the last `/load` between `start` and `end`, from its own log.
async fn last_load(ssh: &SshClient, start: f64, end: f64) -> f64 {
    checked(
        ssh,
        "XDG_RUNTIME_DIR=/run/user/$(id -u) podman logs fadogen-caddy 2>&1",
    )
    .await
    .lines()
    .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
    .filter(|entry| {
        entry["logger"] == "admin.api"
            && entry["msg"] == "received request"
            && entry["uri"] == "/load"
    })
    .filter_map(|entry| entry["ts"].as_f64())
    .filter(|ts| (start..=end).contains(ts))
    .reduce(f64::max)
    .expect("the switch reloads the proxy")
}

pub(super) struct Probes {
    switching: StreamProbe,
    other_site: StreamProbe,
    started: f64,
}

impl Probes {
    pub(super) async fn open(ssh: &SshClient) -> Self {
        // One WebSocket on the switching site and one on the other site, held
        // across the switch reload.
        let switching = StreamProbe::open(ssh, "shared.example.com").await;
        let other_site = StreamProbe::open(ssh, "retained.example.com").await;
        let started = vm_clock(ssh).await;

        Self {
            switching,
            other_site,
            started,
        }
    }

    pub(super) async fn verify(self, ssh: &SshClient, site_id: &str) {
        let Self {
            switching,
            other_site,
            started,
        } = self;
        let returned = vm_clock(ssh).await;
        checked(ssh, &format!("touch {PROBE_STOP}")).await;
        let reload = last_load(ssh, started, returned).await;
        let stopped_at = format!(
            "export XDG_RUNTIME_DIR=/run/user/$(id -u); date -d \"$(systemctl --user show \
             fadogen-{site_id}-blue.service -p InactiveEnterTimestamp --value --timestamp=us+utc)\" +%s.%N"
        );
        let blue_stopped: f64 = checked(ssh, &stopped_at).await.parse().unwrap();
        eprintln!(
            "MEASURED: the switch reloaded the proxy {:.2} s after the deployment started; \
         the old colour stopped {:.2} s and the deployment returned {:.2} s after the reload",
            reload - started,
            blue_stopped - reload,
            returned - reload
        );
        let mut outcomes = Vec::new();
        for probe in [&switching, &other_site] {
            let outcome = probe.outcome(ssh).await;
            let since = |key: &str| outcome[key].as_f64().map(|time| time - reload);
            eprintln!(
                "MEASURED: WebSocket of {}: {} {:.2} s after the reload, last echo {:?} s after it, {} echoes",
                probe.host,
                outcome["event"],
                since("t").unwrap(),
                since("lastEcho"),
                outcome["echoes"]
            );
            outcomes.push(outcome);
        }
        let [switching_outcome, other_outcome] =
            <[serde_json::Value; 2]>::try_from(outcomes).unwrap();
        let closed = |outcome: &serde_json::Value| {
            (outcome["event"] == "closed").then(|| outcome["t"].as_f64().unwrap() - reload)
        };
        // Checked before the routes are read, so a route without a close delay
        // fails on the stream it closed rather than on its missing field.
        assert!(
            closed(&other_outcome).is_none_or(|after| after >= 5.0),
            "another site's WebSocket closed at the switch reload"
        );
        let routes: serde_json::Value = serde_json::from_str(
            &checked(
                ssh,
                "curl -sS --fail --unix-socket .config/fadogen/caddy/admin.sock \
             http://localhost/config/apps/http/servers/https/routes",
            )
            .await,
        )
        .unwrap();
        let delays: Vec<(String, f64)> = [switching.host, other_site.host]
            .iter()
            .map(|host| {
                let route = routes
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|route| route["match"][0]["host"][0] == *host)
                    .unwrap();
                let delay = route["handle"][0]["stream_close_delay"]
                    .as_str()
                    .and_then(|delay| delay.strip_suffix('s'))
                    .unwrap_or_else(|| {
                        panic!("the route of {host} carries a stream close delay in seconds")
                    })
                    .parse()
                    .unwrap();
                (host.to_string(), delay)
            })
            .collect();
        let delay = delays[0].1;
        assert!(
            delays.iter().all(|(_, other)| *other == delay),
            "every site route carries the same close delay: {delays:?}"
        );
        // Caddy starts the close timer once it has received the /load.

        assert!(
            retained_stream_survived(&other_outcome, reload, delay),
            "the retained stream must echo through the {delay} s delay: {other_outcome}"
        );
        let after = closed(&switching_outcome)
            .expect("the switching site's WebSocket closes by the end of the drain");
        assert!(
            switching_outcome["lastEcho"].as_f64().unwrap() - reload >= delay - POLL_MARGIN,
            "the switching site's WebSocket stopped echoing before the {delay} s delay"
        );
        assert!(
            after <= blue_stopped - reload + POLL_MARGIN,
            "the switching site's WebSocket outlived the old colour"
        );
        eprintln!(
            "QUALIFIED: both WebSockets outlived the switch reload by the {delay} s close delay, \
         the switching site's on its old colour until the drain stopped it"
        );
    }
}

// Echoes arrive four times per second. Draining polls once per second.
const POLL_MARGIN: f64 = 1.0;

fn retained_stream_survived(outcome: &serde_json::Value, reload: f64, delay: f64) -> bool {
    matches!(outcome["event"].as_str(), Some("closed" | "stopped"))
        && outcome["t"]
            .as_f64()
            .is_some_and(|end| end - reload >= delay)
        && outcome["lastEcho"]
            .as_f64()
            .is_some_and(|echo| echo - reload >= delay - POLL_MARGIN)
}

#[test]
fn the_retained_site_must_echo_through_the_delay() {
    let reload = 100.0;
    let delay = 5.0;
    for invalid in [
        serde_json::json!({"event":"limit","t":130.0,"lastEcho":129.8}),
        serde_json::json!({"event":"closed","t":105.0,"lastEcho":100.1}),
        serde_json::json!({"event":"stopped","t":110.0,"lastEcho":null}),
        serde_json::json!({"event":"unexpected","t":110.0,"lastEcho":109.8}),
    ] {
        assert!(
            !retained_stream_survived(&invalid, reload, delay),
            "{invalid}"
        );
    }
    for event in ["closed", "stopped"] {
        let valid = serde_json::json!({"event":event,"t":105.1,"lastEcho":104.9});
        assert!(retained_stream_survived(&valid, reload, delay), "{event}");
    }
}
