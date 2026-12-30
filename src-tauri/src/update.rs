//! App updates: looks for a newer release on GitHub, tells the user once and installs
//! it when asked. Only packages signed with the project's key are accepted.

use crate::i18n;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_updater::{Update, UpdaterExt};
use tokio::time::{sleep, timeout};

/// Leaves the network time to come up when the app starts with Windows.
const FIRST_CHECK: Duration = Duration::from_secs(10);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// After a failed check, e.g. without an Internet connection.
const RETRY: Duration = Duration::from_secs(15 * 60);
const CHECK_WAIT: Duration = Duration::from_secs(30);
const DOWNLOAD_WAIT: Duration = Duration::from_secs(10 * 60);

#[derive(Default)]
pub struct Updates {
    found: Mutex<Option<Update>>,
    installing: AtomicBool,
}

async fn check(app: &AppHandle) -> Result<Option<Update>, String> {
    let updater = app.updater().map_err(|e| e.to_string())?;
    timeout(CHECK_WAIT, updater.check()).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
}

/// Checks in the background for as long as the app runs. A failed check is silent:
/// the TV can be controlled without an Internet connection.
pub async fn run(app: AppHandle) {
    let state = app.state::<Updates>();
    let mut notified: Option<String> = None;
    sleep(FIRST_CHECK).await;
    loop {
        let pause = match check(&app).await {
            Ok(found) => {
                let version = found.as_ref().map(|u| u.version.clone());
                *state.found.lock().unwrap() = found;
                let _ = app.emit("app-update", &version);
                if let Some(v) = version.filter(|v| notified.as_ref() != Some(v)) {
                    let _ = app
                        .notification()
                        .builder()
                        .title(i18n::tf("update_title", &[("version", &v)]))
                        .body(i18n::t("update_body"))
                        .show();
                    notified = Some(v);
                }
                CHECK_EVERY
            }
            Err(e) => {
                eprintln!("update check failed: {e}");
                RETRY
            }
        };
        sleep(pause).await;
    }
}

/// Version available, if any.
#[tauri::command]
pub fn get_update(state: State<'_, Updates>) -> Option<String> {
    state.found.lock().unwrap().as_ref().map(|u| u.version.clone())
}

fn percent(done: u64, total: Option<u64>) -> Option<u64> {
    total.filter(|t| *t > 0).map(|t| (done * 100 / t).min(100))
}

/// Downloads the update and starts its installer, which closes the app and reopens it:
/// this command only returns if something went wrong.
#[tauri::command]
pub async fn install_update(app: AppHandle, state: State<'_, Updates>) -> Result<(), String> {
    let Some(update) = state.found.lock().unwrap().clone() else { return Ok(()) };
    if state.installing.swap(true, Ordering::SeqCst) {
        return Ok(()); // already in progress
    }
    let (mut done, mut shown) = (0, None);
    let progress = |chunk: usize, total: Option<u64>| {
        done += chunk as u64;
        let now = percent(done, total);
        if now != shown {
            shown = now;
            let _ = app.emit("update-progress", now);
        }
    };
    let res = match timeout(DOWNLOAD_WAIT, update.download(progress, || {})).await {
        Ok(Ok(package)) => update.install(package).map_err(|e| e.to_string()),
        Ok(Err(e)) => Err(e.to_string()),
        Err(e) => Err(e.to_string()),
    };
    state.installing.store(false, Ordering::SeqCst);
    res.map_err(|e| i18n::tf("update_failed", &[("err", &e)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_needs_a_known_size() {
        assert_eq!(percent(50, Some(200)), Some(25));
        assert_eq!(percent(300, Some(200)), Some(100));
        assert_eq!(percent(50, None), None);
        assert_eq!(percent(0, Some(0)), None);
    }
}
