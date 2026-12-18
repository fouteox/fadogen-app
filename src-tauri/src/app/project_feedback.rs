//! Desktop feedback remains available when Linux has destroyed the webview.
use crate::AppState;
use crate::domain::{projects::processes::Status, settings::repository};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use tauri::Manager;
use tauri_plugin_notification::NotificationExt;

pub(super) async fn french(app: &tauri::AppHandle) -> bool {
    repository::get_settings(&app.state::<AppState>().db)
        .await
        .ok()
        .and_then(|settings| settings.language)
        .or_else(tauri_plugin_os::locale)
        .is_some_and(|language| language.split(['-', '_']).next() == Some("fr"))
}

const LONG_START: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Starts(BTreeMap<String, Instant>);

impl Starts {
    fn finished(
        &mut self,
        now: Instant,
        activity: BTreeMap<String, Status>,
    ) -> Vec<(String, Status)> {
        let mut finished = Vec::new();
        self.0.retain(|id, since| {
            if activity.get(id) == Some(&Status::Starting) {
                return true;
            }
            if now.duration_since(*since) >= LONG_START
                && let Some(status @ (Status::Running | Status::Exited { .. })) = activity.get(id)
            {
                finished.push((id.clone(), status.clone()));
            }
            false
        });
        for (id, status) in activity {
            if status == Status::Starting {
                self.0.entry(id).or_insert(now);
            }
        }
        finished
    }
}

pub(super) async fn watch(app: tauri::AppHandle) {
    let state = app.state::<AppState>();
    let mut starts = Starts::default();
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        if super::lifecycle::SHUTTING_DOWN.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        let processes = &state.projects.processes;
        for (id, status) in starts.finished(Instant::now(), processes.compiled_server_states()) {
            if app
                .get_webview_window("main")
                .is_some_and(|w| w.is_focused().unwrap_or(true))
            {
                continue;
            }
            let Ok(project) = state.projects.service.get_project(&id).await else {
                continue;
            };
            let body = match (status, french(&app).await) {
                (Status::Running, true) => "Le serveur de développement est prêt.",
                (Status::Running, false) => "The development server is ready.",
                (Status::Exited { .. }, true) => {
                    "Échec du démarrage. Consultez le journal du serveur."
                }
                (Status::Exited { .. }, false) => "Startup failed. Check the server logs.",
                _ => continue,
            };
            if let Err(error) = app
                .notification()
                .builder()
                .title(project.name)
                .body(body)
                .show()
            {
                log::warn!("Failed to show project notification: {error}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_a_long_start_only_once_and_ignore_short_ones() {
        let mut starts = Starts::default();
        let now = Instant::now();
        let states = |state| BTreeMap::from([("app".to_owned(), state)]);
        assert!(starts.finished(now, states(Status::Starting)).is_empty());
        assert!(starts.finished(now, states(Status::Running)).is_empty());
        starts.finished(now, states(Status::Starting));
        let end = now + LONG_START;
        assert!(starts.finished(end, states(Status::Starting)).is_empty());
        assert_eq!(
            starts.finished(end, states(Status::Running)),
            [("app".to_owned(), Status::Running)]
        );
        assert!(starts.finished(end, states(Status::Running)).is_empty());
        starts.finished(end, states(Status::Starting));
        assert!(
            starts
                .finished(end + LONG_START, states(Status::Stopped))
                .is_empty()
        );
    }
}
