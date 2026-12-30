//! Keeps the interface up to date with the real state of the TV in use.
//!
//! While the panel is visible, or the TV is powering on, the connection is reopened
//! as soon as the TV answers;
//! every change is sent to the interface as a `tv-status` event.

use crate::AppState;
use serde::Serialize;
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::{net::TcpStream, sync::Notify, time::timeout};

/// Pause between two attempts to reach a TV that does not answer.
const RETRY: Duration = Duration::from_millis(1500);
/// Pause after a TV that answers refused the connection (e.g. while it starts up).
const RETRY_REFUSED: Duration = Duration::from_secs(4);
/// Pause between two attempts while the TV is powering on.
const RETRY_WAKING: Duration = Duration::from_millis(500);
const PROBE_WAIT: Duration = Duration::from_millis(800);
/// How long a TV may take to start after the power-on packet.
const WAKE_WAIT: Duration = Duration::from_secs(45);

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Link {
    /// Nothing known yet.
    #[default]
    Connecting,
    Unpaired,
    Offline,
    Standby,
    /// Power-on packet sent, the TV is not on yet.
    Waking,
    On,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Status {
    /// Grows at every change: the interface drops a status older than the one shown.
    seq: u64,
    /// Id of the TV described: the interface ignores a status of another TV.
    tv: Option<String>,
    link: Link,
    volume: Option<i64>,
    muted: Option<bool>,
}

#[derive(Default)]
pub struct Shared {
    wake_up: Notify,
    waking_until: Mutex<Option<Instant>>,
    status: Mutex<Status>,
}

impl Shared {
    /// Makes the monitor check again right away.
    pub fn kick(&self) {
        self.wake_up.notify_one();
    }

    pub fn set_waking(&self, waking: bool) {
        *self.waking_until.lock().unwrap() = waking.then(|| Instant::now() + WAKE_WAIT);
        self.kick();
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    fn is_waking(&self) -> bool {
        self.waking_until.lock().unwrap().is_some_and(|t| Instant::now() < t)
    }
}

/// `on` is the power state of an open connection (`Some(None)` = not known yet),
/// `down` says that the TV did not answer.
fn link(can_connect: bool, on: Option<Option<bool>>, down: bool, waking: bool) -> Link {
    match on {
        Some(Some(true)) => Link::On,
        _ if !can_connect => Link::Unpaired,
        _ if waking => Link::Waking,
        Some(Some(false)) => Link::Standby,
        Some(None) => Link::Connecting,
        None if down => Link::Offline,
        None => Link::Connecting,
    }
}

fn panel_visible(app: &AppHandle) -> bool {
    app.get_webview_window("main").and_then(|w| w.is_visible().ok()).unwrap_or(false)
}

async fn answers(ip: &str) -> bool {
    matches!(timeout(PROBE_WAIT, TcpStream::connect((ip.trim(), 3001))).await, Ok(Ok(_)))
}

pub async fn run(app: AppHandle) {
    let state = app.state::<AppState>();
    let shared = &state.monitor;
    let mut down = false;
    let mut last_tv: Option<String> = None;
    loop {
        // Busy while a connection or a pairing is in progress: the status is not known.
        let Ok(s) = state.ssap.try_lock() else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let tv = state.cfg.lock().unwrap().active.clone();
        let (ip, can_connect) = (s.ip.clone(), s.can_connect());
        let session = s.current().cloned();
        drop(s);

        if tv != last_tv {
            if last_tv.is_some() {
                *shared.waking_until.lock().unwrap() = None; // it was about the previous TV
            }
            last_tv = tv.clone();
            down = false;
        }
        let mut live = session.as_ref().map(|c| c.live());
        // The handle is not kept: it would hold the connection to a replaced TV open.
        drop(session);
        let seen = live.as_mut().map(|l| l.borrow_and_update().clone());
        if let Some(l) = &seen {
            down = !l.alive;
        }
        let seen = seen.filter(|l| l.alive);

        let waking = shared.is_waking();
        let link = link(can_connect, seen.as_ref().map(|l| l.on), down, waking);
        if link == Link::On {
            *shared.waking_until.lock().unwrap() = None;
        }
        let shown = shared.status();
        let mut status = Status {
            seq: shown.seq,
            tv,
            link,
            volume: seen.as_ref().and_then(|l| l.volume),
            muted: seen.as_ref().and_then(|l| l.muted),
        };
        if status != shown {
            status.seq += 1;
            *shared.status.lock().unwrap() = status.clone();
            let _ = app.emit("tv-status", &status);
        }

        let mut pause = if waking { Duration::from_secs(1) } else { Duration::from_secs(3600) };
        if seen.is_none() && can_connect && (waking || panel_visible(&app)) {
            pause = if waking { RETRY_WAKING } else { RETRY };
            if answers(&ip).await {
                match crate::session(&state).await {
                    Ok(_) => continue,
                    // The TV wants a new pairing: publish it now.
                    Err(_) if !state.ssap.lock().await.can_connect() => continue,
                    Err(_) if !waking => pause = RETRY_REFUSED,
                    Err(_) => {}
                }
            }
            if !down {
                down = true;
                continue; // publish it now, then keep trying
            }
        }

        let alive = seen.is_some();
        tokio::select! {
            _ = shared.wake_up.notified() => {}
            _ = tokio::time::sleep(pause) => {}
            _ = async { let _ = live.as_mut().unwrap().changed().await; }, if alive => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_follows_the_power_state() {
        assert_eq!(link(true, Some(Some(true)), false, false), Link::On);
        assert_eq!(link(true, Some(Some(true)), false, true), Link::On);
        assert_eq!(link(true, Some(Some(false)), false, false), Link::Standby);
        assert_eq!(link(true, Some(Some(false)), false, true), Link::Waking);
        assert_eq!(link(true, Some(None), false, false), Link::Connecting);
    }

    #[test]
    fn link_without_a_connection() {
        assert_eq!(link(true, None, false, false), Link::Connecting);
        assert_eq!(link(true, None, true, false), Link::Offline);
        assert_eq!(link(true, None, true, true), Link::Waking);
        assert_eq!(link(false, None, true, true), Link::Unpaired);
    }
}
