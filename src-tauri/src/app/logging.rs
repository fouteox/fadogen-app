//! Development logs use the same Tauri logger for log and tracing events.
use log::{LevelFilter, Log, Record};
use tracing::{Event, Metadata, Subscriber};
use tracing_log::AsLog;
use tracing_subscriber::{
    Layer,
    fmt::format::{DefaultFields, FormatFields, Writer},
    layer::{Context, SubscriberExt},
};

// Fern matches Rust module paths. iroh's QUIC and DNS transports log through
// their own crates, so setting a level for "iroh" alone misses their events.
pub(super) fn transport_levels(
    requested: Option<&str>,
) -> impl Iterator<Item = (&'static str, LevelFilter)> {
    let level = match requested.and_then(|name| name.trim().parse().ok()) {
        Some(level @ (LevelFilter::Info | LevelFilter::Debug | LevelFilter::Trace)) => level,
        _ => LevelFilter::Warn,
    };
    [
        "iroh",
        "iroh_base",
        "iroh_dns",
        "iroh_gossip",
        "iroh_metrics",
        "iroh_relay",
        "n0_dns_resolver",
        "netwatch",
        "noq",
        "noq_proto",
        "noq_udp",
        "portmapper",
    ]
    .into_iter()
    .map(move |target| (target, level))
}

// Without a subscriber, tracing's log feature also emits span fields as log
// records. iroh-gossip uses error_span! for routine peer connections. Keep
// context in the registry, but send only actual events to Tauri.
struct Events<L>(L);

impl<S: Subscriber, L: Log + 'static> Layer<S> for Events<L> {
    fn enabled(&self, meta: &Metadata<'_>, _: Context<'_, S>) -> bool {
        self.0.enabled(&meta.as_log())
    }

    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let meta = event.metadata();
        let mut message = String::new();
        if DefaultFields::new()
            .format_fields(Writer::new(&mut message), event)
            .is_err()
        {
            message.push_str(" [incomplete event]");
        }
        self.0.log(
            &Record::builder()
                .metadata(meta.as_log())
                .module_path(meta.module_path())
                .file(meta.file())
                .line(meta.line())
                .args(format_args!("{message}"))
                .build(),
        );
    }
}

pub(super) fn install() {
    // Tauri has already installed the logger. Leave an existing subscriber
    // in control and never install a reverse log-to-tracing adapter.
    let subscriber = tracing_subscriber::registry().with(Events(log::logger()));
    if tracing::subscriber::set_global_default(subscriber).is_err() {
        log::debug!("Keeping the existing tracing subscriber");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use log::Level;
    use std::sync::mpsc::{self, Receiver};
    use tauri_plugin_log::fern;

    fn logger(requested: Option<&str>) -> (Box<dyn Log>, Receiver<String>) {
        let (tx, rx) = mpsc::channel();
        let mut dispatch = fern::Dispatch::new()
            .level(LevelFilter::Debug)
            .level_for("iroh", LevelFilter::Error)
            .level_for("sqlx", LevelFilter::Warn);
        for (target, level) in transport_levels(requested) {
            dispatch = dispatch.level_for(target, level);
        }
        let (_, logger) = dispatch
            .chain(fern::Output::call(move |r| {
                tx.send(format!("{} {} {}", r.level(), r.target(), r.args()))
                    .unwrap();
            }))
            .into_log();
        (logger, rx)
    }

    fn enabled(logger: &dyn Log, target: &str, level: Level) -> bool {
        logger.enabled(&log::Metadata::builder().target(target).level(level).build())
    }

    #[test]
    fn default_and_invalid_settings_keep_transport_warnings_and_errors() {
        for setting in [None, Some(""), Some("off"), Some("error"), Some("invalid")] {
            let (logger, _) = logger(setting);
            for target in [
                "iroh",
                "iroh::endpoint",
                "iroh_gossip::net",
                "iroh_relay::client",
                "noq::endpoint",
                "noq_proto::transport_parameters",
                "noq_udp",
                "netwatch",
                "n0_dns_resolver::resolver",
                "portmapper",
            ] {
                for level in [
                    Level::Error,
                    Level::Warn,
                    Level::Info,
                    Level::Debug,
                    Level::Trace,
                ] {
                    assert_eq!(
                        enabled(&*logger, target, level),
                        level <= Level::Warn,
                        "{setting:?} {target} {level}"
                    );
                }
            }
        }
    }

    #[test]
    fn diagnostics_only_raise_the_selected_transport_levels() {
        for (setting, threshold) in [
            ("info", Level::Info),
            (" DEBUG ", Level::Debug),
            ("trace", Level::Trace),
        ] {
            let (logger, _) = logger(Some(setting));
            for level in [
                Level::Error,
                Level::Warn,
                Level::Info,
                Level::Debug,
                Level::Trace,
            ] {
                for target in ["iroh::endpoint", "noq_proto::connection"] {
                    assert_eq!(enabled(&*logger, target, level), level <= threshold);
                }
                for target in ["iroh_tools", "fadogen_lib::domain::teams::sync"] {
                    assert_eq!(enabled(&*logger, target, level), level <= Level::Debug);
                }
                assert_eq!(
                    enabled(&*logger, "sqlx::query", level),
                    level <= Level::Warn
                );
            }
        }
    }

    #[test]
    fn events_are_forwarded_once_without_leaking_span_fields() {
        let (logger, rx) = logger(None);
        let subscriber = tracing_subscriber::registry().with(Events(logger));
        tracing::subscriber::with_default(subscriber, || {
            tracing::debug!(target: "noq_proto::transport_parameters", "address discovery enabled for peer");
            let _gossip =
                tracing::error_span!(target: "iroh_gossip::net", "gossip", me = "private")
                    .entered();
            tracing::error!(target: "iroh_gossip::net", "real error");
            tracing::warn!(target: "iroh_relay::client", "disconnect");
            let _other =
                tracing::debug_span!(target: "other", "request", token = "secret").entered();
            assert_eq!(
                tracing::Span::current().metadata().unwrap().name(),
                "request"
            );
            tracing::debug!(target: "other::dependency", count = 2, "diagnostic");
        });
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            [
                "ERROR iroh_gossip::net real error",
                "WARN iroh_relay::client disconnect",
                "DEBUG other::dependency diagnostic count=2",
            ]
        );
    }
}
