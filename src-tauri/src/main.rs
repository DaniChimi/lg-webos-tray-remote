#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod capture;
mod discovery;
mod dpapi;
mod i18n;
mod monitor;
mod share;
mod ssap;
mod update;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, PhysicalPosition, Rect, State, WebviewWindow, WindowEvent,
};

// ---------------------------------------------------------------- configuration

/// A saved TV: each one has its own address, MAC and pairing key.
#[derive(Clone)]
struct TvProfile {
    /// Stable identifier: the IP can change (DHCP), the id does not.
    id: String,
    /// Name chosen by the user; empty = not set.
    name: String,
    ip: String,
    mac: Option<String>,
    client_key: Option<String>,
}

#[derive(Clone, Default)]
struct Config {
    tvs: Vec<TvProfile>,
    /// Id of the TV in use (the last one used).
    active: Option<String>,
    /// `None` = system language; otherwise `it` or `en`.
    lang: Option<String>,
}

impl Config {
    fn active(&self) -> Option<&TvProfile> {
        let id = self.active.as_deref()?;
        self.tvs.iter().find(|t| t.id == id)
    }

    fn active_mut(&mut self) -> Option<&mut TvProfile> {
        let id = self.active.clone()?;
        self.tvs.iter_mut().find(|t| t.id == id)
    }

    /// Address of the TV in use, empty if there is none.
    fn active_ip(&self) -> String {
        self.active().map(|t| t.ip.clone()).unwrap_or_default()
    }

    /// Target for the SSAP client: address and pairing key of the TV in use.
    fn target(&self) -> (String, Option<String>) {
        self.active().map(|t| (t.ip.clone(), t.client_key.clone())).unwrap_or_default()
    }

}

/// New profile identifier, unique within the list.
fn new_tv_id(tvs: &[TvProfile]) -> String {
    let mut n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default();
    loop {
        let id = format!("tv-{n:x}");
        if !tvs.iter().any(|t| t.id == id) {
            return id;
        }
        n += 1;
    }
}

struct AppState {
    ssap: tokio::sync::Mutex<ssap::Ssap>,
    cfg: Mutex<Config>,
    file: PathBuf,
    monitor: monitor::Shared,
}

/// On-disk format of a saved TV: the pairing key is encrypted with DPAPI
/// (only this Windows user, on this PC, can read it).
#[derive(Serialize, Deserialize, Default)]
struct DiskTv {
    id: String,
    #[serde(default)]
    name: String,
    ip: String,
    #[serde(default)]
    mac: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_key_enc: Option<String>,
    /// Only appears when DPAPI is unavailable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_key: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
struct DiskConfig {
    #[serde(default)]
    tvs: Vec<DiskTv>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    active: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lang: Option<String>,
    // Single-TV format (up to 0.3.0): only read, then migrated to `tvs`.
    #[serde(default, skip_serializing)]
    ip: Option<String>,
    #[serde(default, skip_serializing)]
    mac: Option<String>,
    #[serde(default, skip_serializing)]
    client_key_enc: Option<String>,
    #[serde(default, skip_serializing)]
    client_key: Option<String>,
}

/// Reads a stored key. The boolean says the file must be rewritten (plain-text key).
fn open_key(enc: &Option<String>, plain: &Option<String>) -> (Option<String>, bool) {
    match (enc, plain) {
        (Some(e), _) => (dpapi::open(e), false), // cannot be decrypted: a new pairing will be needed
        (None, Some(p)) => (Some(p.clone()), true),
        (None, None) => (None, false),
    }
}

/// Reads the configuration. The boolean says the file must be rewritten
/// (old single-TV format, or a plain-text key).
fn load_config(file: &std::path::Path) -> (Config, bool) {
    let parsed = fs::read_to_string(file)
        .ok()
        .and_then(|t| serde_json::from_str::<DiskConfig>(&t).ok());
    let Some(d) = parsed else { return (Config::default(), false) };

    let mut rewrite = false;
    let mut tvs: Vec<TvProfile> = Vec::new();
    for t in d.tvs {
        let (key, plain) = open_key(&t.client_key_enc, &t.client_key);
        rewrite |= plain;
        tvs.push(TvProfile { id: t.id, name: t.name, ip: t.ip, mac: t.mac, client_key: key });
    }
    let mut active = d.active;
    // Migration from the single-TV format: that TV becomes the first profile.
    if let Some(ip) = d.ip.filter(|ip| !ip.trim().is_empty()) {
        if tvs.is_empty() {
            let (key, _) = open_key(&d.client_key_enc, &d.client_key);
            let id = new_tv_id(&tvs);
            active = Some(id.clone());
            tvs.push(TvProfile { id, name: String::new(), ip, mac: d.mac, client_key: key });
        }
        rewrite = true;
    }
    if !active.as_ref().is_some_and(|id| tvs.iter().any(|t| &t.id == id)) {
        active = tvs.first().map(|t| t.id.clone());
    }
    let cfg = Config { tvs, active, lang: d.lang.filter(|l| l == "it" || l == "en") };
    (cfg, rewrite)
}

impl AppState {
    fn persist(&self) -> Result<(), String> {
        let cfg = self.cfg.lock().unwrap().clone();
        if let Some(dir) = self.file.parent() {
            fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let tvs = cfg
            .tvs
            .iter()
            .map(|t| {
                let sealed = t.client_key.as_deref().and_then(dpapi::seal);
                DiskTv {
                    id: t.id.clone(),
                    name: t.name.clone(),
                    ip: t.ip.clone(),
                    mac: t.mac.clone(),
                    // if encryption is unavailable the value is kept, so the pairing is not lost
                    client_key: if sealed.is_none() { t.client_key.clone() } else { None },
                    client_key_enc: sealed,
                }
            })
            .collect();
        let disk = DiskConfig { tvs, active: cfg.active.clone(), lang: cfg.lang.clone(), ..Default::default() };
        let text = serde_json::to_string_pretty(&disk).map_err(|e| e.to_string())?;
        fs::write(&self.file, text).map_err(|e| e.to_string())
    }
}

/// A saved TV as the interface sees it (the pairing key is not visible).
#[derive(Serialize)]
struct PublicTv {
    id: String,
    name: String,
    ip: String,
    mac: Option<String>,
    paired: bool,
}

/// Configuration data visible to the interface. `ip`, `mac` and `paired`
/// describe the TV in use.
#[derive(Serialize)]
struct PublicConfig {
    /// Id of the TV in use.
    active: Option<String>,
    name: String,
    ip: String,
    mac: Option<String>,
    paired: bool,
    tvs: Vec<PublicTv>,
    /// Path of the configuration file on disk.
    file: String,
    /// The user's choice: `auto`, `it` or `en`.
    lang: String,
    /// Language in use (`it` or `en`).
    lang_effective: String,
}

fn public(cfg: &Config, file: &std::path::Path) -> PublicConfig {
    let tv = cfg.active();
    PublicConfig {
        active: tv.map(|t| t.id.clone()),
        name: tv.map(|t| t.name.clone()).unwrap_or_default(),
        ip: tv.map(|t| t.ip.clone()).unwrap_or_default(),
        mac: tv.and_then(|t| t.mac.clone()),
        paired: tv.is_some_and(|t| t.client_key.is_some()),
        tvs: cfg
            .tvs
            .iter()
            .map(|t| PublicTv {
                id: t.id.clone(),
                name: t.name.clone(),
                ip: t.ip.clone(),
                mac: t.mac.clone(),
                paired: t.client_key.is_some(),
            })
            .collect(),
        file: file.display().to_string(),
        lang: cfg.lang.clone().unwrap_or_else(|| "auto".to_string()),
        lang_effective: i18n::current().to_string(),
    }
}

// ---------------------------------------------------------------- commands

/// Tray menu in the current language.
fn build_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let open = MenuItem::with_id(app, "open", i18n::t("tray_open"), true, None::<&str>)?;
    let off = MenuItem::with_id(app, "off", i18n::t("tray_off"), true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", i18n::t("tray_quit"), true, None::<&str>)?;
    Menu::with_items(app, &[&open, &off, &quit])
}

/// Rebuilds the menu and the icon tooltip after a language change.
fn refresh_tray(app: &AppHandle) {
    if let Some(tray) = app.tray_by_id("main") {
        if let Ok(menu) = build_menu(app) {
            let _ = tray.set_menu(Some(menu));
        }
        let _ = tray.set_tooltip(Some(i18n::t("tray_tooltip")));
    }
}

/// Changes the language: `it`, `en` or `auto` (Windows language).
#[tauri::command]
fn set_language(app: AppHandle, state: State<'_, AppState>, lang: String) -> Result<PublicConfig, String> {
    let chosen = match lang.as_str() {
        "it" | "en" => Some(lang),
        _ => None,
    };
    state.cfg.lock().unwrap().lang = chosen.clone();
    i18n::set(&chosen.unwrap_or_else(i18n::system_lang));
    state.persist()?;
    refresh_tray(&app);
    Ok(public(&state.cfg.lock().unwrap(), &state.file))
}

#[tauri::command]
fn get_config(state: State<'_, AppState>) -> PublicConfig {
    public(&state.cfg.lock().unwrap(), &state.file)
}

fn parse_ip(ip: &str) -> Result<String, String> {
    let ip = ip.trim().to_string();
    if ip.parse::<std::net::Ipv4Addr>().is_err() {
        return Err(i18n::t("ip_invalid"));
    }
    Ok(ip)
}

fn parse_optional_mac(mac: Option<String>) -> Result<Option<String>, String> {
    let mac = mac.map(|m| m.trim().to_string()).filter(|m| !m.is_empty());
    if let Some(m) = &mac {
        parse_mac(m)?;
    }
    Ok(mac)
}

/// Edits the TV in use (name, IP, MAC); without one, creates it.
#[tauri::command]
async fn save_config(
    state: State<'_, AppState>,
    ip: String,
    mac: Option<String>,
    name: Option<String>,
) -> Result<PublicConfig, String> {
    let ip = parse_ip(&ip)?;
    let mac = parse_optional_mac(mac)?;
    // The SSAP lock is taken first: no request may store a key while the target changes.
    let mut s = state.ssap.lock().await;
    let ((target_ip, key), out) = {
        let mut cfg = state.cfg.lock().unwrap();
        if cfg.active().is_none() {
            let id = new_tv_id(&cfg.tvs);
            cfg.tvs.push(TvProfile { id: id.clone(), name: String::new(), ip: ip.clone(), mac: None, client_key: None });
            cfg.active = Some(id);
        }
        let tv = cfg.active_mut().expect("active TV just ensured");
        if tv.ip != ip {
            tv.client_key = None; // the key is only valid for that TV
        }
        tv.ip = ip;
        tv.mac = mac;
        if let Some(n) = name {
            tv.name = n.trim().to_string();
        }
        (cfg.target(), public(&cfg, &state.file))
    };
    state.persist()?;
    s.set_target(target_ip, key);
    state.monitor.kick();
    Ok(out)
}

/// Adds a TV found on the network and makes it the one in use. A TV that is
/// already saved (same IP or same MAC) is reused, keeping its pairing key.
#[tauri::command]
async fn add_tv(
    state: State<'_, AppState>,
    ip: String,
    mac: Option<String>,
    name: Option<String>,
) -> Result<PublicConfig, String> {
    let ip = parse_ip(&ip)?;
    let mac = parse_optional_mac(mac)?;
    let mut s = state.ssap.lock().await;
    let ((target_ip, key), out) = {
        let mut cfg = state.cfg.lock().unwrap();
        // Same MAC = same TV. The IP alone only counts when a MAC is missing: two
        // TVs on different networks (home, office) can have the same address.
        let same_tv = |t: &TvProfile| match (&t.mac, &mac) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => t.ip == ip,
        };
        let id = match cfg.tvs.iter().position(same_tv) {
            Some(i) => {
                let tv = &mut cfg.tvs[i];
                tv.ip = ip; // the address may have changed (DHCP)
                if mac.is_some() {
                    tv.mac = mac;
                }
                tv.id.clone()
            }
            None => {
                let id = new_tv_id(&cfg.tvs);
                let name = name.map(|n| n.trim().to_string()).unwrap_or_default();
                cfg.tvs.push(TvProfile { id: id.clone(), name, ip, mac, client_key: None });
                id
            }
        };
        cfg.active = Some(id);
        (cfg.target(), public(&cfg, &state.file))
    };
    state.persist()?;
    s.set_target(target_ip, key);
    state.monitor.kick();
    Ok(out)
}

/// Switches to another saved TV.
#[tauri::command]
async fn select_tv(state: State<'_, AppState>, id: String) -> Result<PublicConfig, String> {
    let mut s = state.ssap.lock().await;
    let ((target_ip, key), out, changed) = {
        let mut cfg = state.cfg.lock().unwrap();
        if !cfg.tvs.iter().any(|t| t.id == id) {
            return Err(i18n::t("tv_unknown"));
        }
        let changed = cfg.active.as_deref() != Some(id.as_str());
        cfg.active = Some(id);
        (cfg.target(), public(&cfg, &state.file), changed)
    };
    if changed {
        state.persist()?;
        s.set_target(target_ip, key);
        state.monitor.kick();
    }
    Ok(out)
}

/// Removes the TV in use from the saved ones (pairing key, IP and MAC) and
/// switches to the next one, if any. The TV is left untouched: the app's
/// entry stays in its device list.
#[tauri::command]
async fn unpair(state: State<'_, AppState>) -> Result<PublicConfig, String> {
    let mut s = state.ssap.lock().await;
    let ((target_ip, key), out) = {
        let mut cfg = state.cfg.lock().unwrap();
        let removed = cfg.active.take();
        cfg.tvs.retain(|t| Some(&t.id) != removed.as_ref());
        cfg.active = cfg.tvs.first().map(|t| t.id.clone());
        (cfg.target(), public(&cfg, &state.file))
    };
    state.persist()?;
    s.set_target(target_ip, key);
    state.monitor.kick();
    Ok(out)
}

/// Ids of the saved TVs that answer on the SSAP port right now, checked in parallel.
#[tauri::command]
async fn reachable_tvs(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    let tvs: Vec<(String, String, Option<String>)> =
        state.cfg.lock().unwrap().tvs.iter().map(|t| (t.id.clone(), t.ip.clone(), t.mac.clone())).collect();
    tauri::async_runtime::spawn_blocking(move || {
        let probes: Vec<_> = tvs
            .into_iter()
            .map(|(id, ip, mac)| {
                std::thread::spawn(move || {
                    let ip4: std::net::Ipv4Addr = ip.parse().ok()?;
                    let addr = std::net::SocketAddr::from((ip4, 3001));
                    std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(600)).ok()?;
                    // Something answers at that address: with a known MAC, check it is
                    // really this TV and not another one with the same IP on another network.
                    match (mac, arp_lookup(ip4).map(fmt_mac)) {
                        (Some(saved), Some(seen)) if !saved.eq_ignore_ascii_case(&seen) => None,
                        _ => Some(id),
                    }
                })
            })
            .collect();
        probes.into_iter().filter_map(|p| p.join().ok().flatten()).collect()
    })
    .await
    .map_err(|e| e.to_string())
}

/// Saves the pairing key to disk if the connection obtained a new one.
/// The client always talks to the TV in use: every change of TV happens while
/// holding the SSAP lock, which the caller holds here too.
fn sync_key(state: &AppState, s: &mut ssap::Ssap) -> Result<(), String> {
    if s.key_dirty {
        if let Some(tv) = state.cfg.lock().unwrap().active_mut() {
            tv.client_key = s.client_key.clone();
        }
        s.key_dirty = false;
        state.persist()?;
    }
    Ok(())
}

/// The connection to the TV in use, opened if needed. The SSAP lock is only held to
/// connect: commands wait for their reply without blocking each other.
async fn session(state: &AppState) -> Result<ssap::Session, String> {
    let mut s = state.ssap.lock().await;
    let reused = s.current().is_some_and(|c| c.is_alive());
    let res = s.session().await;
    sync_key(state, &mut s)?;
    if !reused && res.is_ok() {
        state.monitor.kick();
    }
    res
}

/// Runs a command on the TV. It is repeated, on a new connection, only if it never
/// left the PC: repeating one the TV may have received would apply it twice.
async fn on_tv<T, F>(state: &AppState, run: impl Fn(ssap::Session) -> F) -> Result<T, String>
where
    F: std::future::Future<Output = Result<T, ssap::ReqError>>,
{
    match run(session(state).await?).await {
        Err(ssap::ReqError::NotSent(_)) => run(session(state).await?).await.map_err(String::from),
        r => r.map_err(String::from),
    }
}

async fn request(state: &AppState, uri: &str, payload: Value) -> Result<Value, String> {
    on_tv(state, |s| {
        let payload = payload.clone();
        async move { s.request(uri, payload).await }
    })
    .await
}

#[tauri::command]
async fn pair(state: State<'_, AppState>) -> Result<PublicConfig, String> {
    let mut s = state.ssap.lock().await;
    let res = s.pair().await;
    sync_key(&state, &mut s)?;
    drop(s);
    state.monitor.kick();
    res?;
    // The TV is reachable: a good moment to store the MAC address.
    remember_mac(&state).await;
    Ok(public(&state.cfg.lock().unwrap(), &state.file))
}

#[tauri::command]
async fn tv_request(
    state: State<'_, AppState>,
    uri: String,
    payload: Option<Value>,
) -> Result<Value, String> {
    request(&state, &uri, payload.unwrap_or_else(|| json!({}))).await
}

#[tauri::command]
async fn tv_button(state: State<'_, AppState>, name: String) -> Result<(), String> {
    let name = name.as_str();
    on_tv(&state, |s| async move { s.button(name).await }).await
}

use discovery::{arp_lookup, fmt_mac};

/// Detects the TV's current MAC and, if it is new or different, saves it in the configuration.
/// Returns the valid MAC (just detected or the one already saved).
async fn remember_mac(state: &AppState) -> Option<String> {
    let ip_text = state.cfg.lock().unwrap().active_ip();
    let ip: std::net::Ipv4Addr = ip_text.parse().ok()?;
    let found = tauri::async_runtime::spawn_blocking(move || arp_lookup(ip))
        .await
        .ok()
        .flatten()
        .map(fmt_mac);
    let mut cfg = state.cfg.lock().unwrap();
    let tv = cfg.active_mut().filter(|t| t.ip == ip_text)?; // the TV in use may have changed meanwhile
    if let Some(mac) = found {
        if tv.mac.as_deref() != Some(mac.as_str()) {
            tv.mac = Some(mac.clone());
            drop(cfg);
            let _ = state.persist();
        }
        return Some(mac);
    }
    tv.mac.clone()
}

#[derive(Serialize)]
struct PowerResult {
    mac: Option<String>,
    /// Present if powering on remotely is not guaranteed.
    warning: Option<String>,
}

/// Updates the MAC and then powers the TV off: intentional order, since it cannot be detected once off.
async fn do_power_off(state: &AppState) -> Result<PowerResult, String> {
    let mac = remember_mac(state).await;
    let warning = if mac.is_none() {
        Some(i18n::t("mac_undetected"))
    } else {
        None
    };
    let s = session(state).await?;
    // `turnOff` can switch on a TV that is already in standby.
    let mut live = s.live();
    let off = live.wait_for(|l| l.on.is_some() || !l.alive).await.is_ok_and(|l| l.on == Some(false));
    if off {
        return Err(i18n::t("already_off"));
    }
    state.monitor.set_waking(false);
    // A TV that is shutting down may close the connection, or go silent, without
    // replying: only an explicit error counts. The status shows what really happened.
    match tokio::time::timeout(Duration::from_secs(2), s.request("ssap://system/turnOff", json!({}))).await {
        Ok(Err(e @ (ssap::ReqError::Tv(_) | ssap::ReqError::NotSent(_)))) => Err(e.into()),
        _ => Ok(PowerResult { mac, warning }),
    }
}

#[tauri::command]
async fn power_off(state: State<'_, AppState>) -> Result<PowerResult, String> {
    do_power_off(&state).await
}

/// Error for a screenshot that could not be written. When *controlled folder access*
/// blocks an app, Windows reports "access denied" or even "file not found".
fn save_error(dir: &std::path::Path, e: std::io::Error) -> String {
    use std::io::ErrorKind::{NotFound, PermissionDenied};
    match e.kind() {
        NotFound | PermissionDenied => i18n::tf("folder_blocked", &[("dir", &dir.display().to_string())]),
        _ => e.to_string(),
    }
}

/// Captures the TV screen and saves the JPEG in Downloads\TV Screenshots: unlike
/// Pictures, Downloads is not protected by *controlled folder access* by default.
/// Goes through the TV's capture service (SSAP), without SSH.
#[tauri::command]
async fn screenshot(app: AppHandle, state: State<'_, AppState>) -> Result<String, String> {
    let reply = request(
        &state,
        "ssap://tv/executeOneShot",
        json!({ "path": "/tmp/tvtray.jpg", "method": "DISPLAY", "format": "JPEG",
                "width": 1920, "height": 1080 }),
    )
    .await?;
    let uri = reply["imageUri"]
        .as_str()
        .ok_or_else(|| i18n::t("tv_no_image"))?
        .to_string();
    let bytes = tauri::async_runtime::spawn_blocking(move || capture::https_get(&uri))
        .await
        .map_err(|e| e.to_string())??;

    let dir = app
        .path()
        .download_dir()
        .map_err(|e| e.to_string())?
        .join("TV Screenshots");
    fs::create_dir_all(&dir).map_err(|e| save_error(&dir, e))?;
    let file = dir.join(format!("tv-{}.jpg", capture::local_stamp()));
    fs::write(&file, &bytes).map_err(|e| save_error(&dir, e))?;
    Ok(file.display().to_string())
}

/// Explorer wants the quotes around the path only: with the whole argument quoted, as
/// `Command::arg` does when there are spaces, it opens Documents instead.
fn select_arg(p: &std::path::Path) -> String {
    format!("/select,\"{}\"", p.display())
}

/// Shows a file in File Explorer.
#[tauri::command]
fn reveal_file(path: String) -> Result<(), String> {
    let p = PathBuf::from(&path);
    if !p.is_file() {
        return Err(i18n::t("file_missing"));
    }
    use std::os::windows::process::CommandExt;
    std::process::Command::new("explorer")
        .raw_arg(select_arg(&p))
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Picks a file and has the TV open it: the PC serves it on the local network for
/// one hour and the TV loads it in its browser.
/// Resizes the image to at most 1920x1080 and saves it as a temporary JPEG to share.
fn prepare_image(src: &std::path::Path) -> Result<std::path::PathBuf, String> {
    use image::{imageops::FilterType, GenericImageView, ImageReader};
    const MAX_W: u32 = 1920;
    const MAX_H: u32 = 1080;
    const MAX_BYTES: u64 = 40 * 1024 * 1024;
    let len = std::fs::metadata(src).map_err(|e| e.to_string())?.len();
    if len > MAX_BYTES {
        return Err(i18n::tf("file_too_big", &[("mb", &(len / (1024 * 1024)).to_string())]));
    }
    let img = ImageReader::open(src)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| i18n::tf("image_unreadable", &[("err", &e.to_string())]))?;
    let (w, h) = img.dimensions();
    let img = if w > MAX_W || h > MAX_H { img.resize(MAX_W, MAX_H, FilterType::Triangle) } else { img };
    let dir = std::env::temp_dir().join("tvtray-share");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stem = src.file_stem().and_then(|n| n.to_str()).unwrap_or("immagine");
    let out = dir.join(format!("{stem}.jpg"));
    let file = std::fs::File::create(&out).map_err(|e| e.to_string())?;
    let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::BufWriter::new(file), 88);
    img.to_rgb8().write_with_encoder(enc).map_err(|e| e.to_string())?;
    Ok(out)
}

#[tauri::command]
async fn send_file(app: AppHandle, state: State<'_, AppState>) -> Result<String, String> {
    use tauri_plugin_dialog::DialogExt;

    let tv_ip: std::net::Ipv4Addr = state
        .cfg
        .lock()
        .unwrap()
        .active_ip()
        .parse()
        .map_err(|_| i18n::t("tv_ip_unset"))?;

    let dialog_app = app.clone();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        dialog_app
            .dialog()
            .file()
            .add_filter(&i18n::t("dlg_images"), &["jpg", "jpeg", "png"])
            .blocking_pick_file()
    })
    .await
    .map_err(|e| e.to_string())?;
    let Some(picked) = picked else { return Ok(String::new()) }; // cancelled

    let path = picked.into_path().map_err(|e| e.to_string())?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
    // A 23-megapixel photo (even at 1.4 MB) froze the TV: it is resized before
    // sharing. The TV is 4K at most; 1920x1080 is more than enough to display it.
    let src = path.clone();
    let path = tauri::async_runtime::spawn_blocking(move || prepare_image(&src))
        .await
        .map_err(|e| e.to_string())??;
    let local = discovery::local_ip_towards(tv_ip).ok_or_else(|| i18n::t("pc_ip_unknown"))?;
    let url = share::start(path, local)?;

    // `system.launcher/open` with a PC address freezes the TV's browser: the browser is
    // launched explicitly instead, as in the case verified with the spike.
    request(
        &state,
        "ssap://system.launcher/launch",
        json!({ "id": "com.webos.app.browser", "params": { "target": url } }),
    )
    .await?;
    Ok(name)
}

#[tauri::command]
fn get_autostart(app: AppHandle) -> Result<bool, String> {
    use tauri_plugin_autostart::ManagerExt;
    app.autolaunch().is_enabled().map_err(|e| e.to_string())
}

#[tauri::command]
fn set_autostart(app: AppHandle, enabled: bool) -> Result<bool, String> {
    use tauri_plugin_autostart::ManagerExt;
    let launcher = app.autolaunch();
    if enabled {
        launcher.enable().map_err(|e| e.to_string())?;
    } else {
        launcher.disable().map_err(|e| e.to_string())?;
    }
    launcher.is_enabled().map_err(|e| e.to_string())
}

/// Magic Remote pointer: `kind` is "move", "click" or "scroll".
#[tauri::command]
async fn tv_pointer(
    state: State<'_, AppState>,
    kind: String,
    dx: Option<i32>,
    dy: Option<i32>,
) -> Result<(), String> {
    // Clamped values: an anomalous movement must not be able to flood the TV.
    let (dx, dy) = (dx.unwrap_or(0).clamp(-200, 200), dy.unwrap_or(0).clamp(-200, 200));
    match kind.as_str() {
        "move" => on_tv(&state, |s| async move { s.pointer_move(dx, dy).await }).await,
        "click" => on_tv(&state, |s| async move { s.pointer_click().await }).await,
        "scroll" => on_tv(&state, |s| async move { s.pointer_scroll(dy).await }).await,
        _ => Err(i18n::t("pointer_invalid")),
    }
}

fn parse_mac(text: &str) -> Result<[u8; 6], String> {
    let parts: Vec<&str> = text.split(|c| c == ':' || c == '-').collect();
    if parts.len() != 6 {
        return Err(i18n::t("mac_format"));
    }
    let mut out = [0u8; 6];
    for (i, p) in parts.iter().enumerate() {
        out[i] = u8::from_str_radix(p, 16).map_err(|_| i18n::t("mac_invalid"))?;
    }
    Ok(out)
}

/// Looks for LG webOS TVs on the local network (SSDP, falling back to port 3001).
#[tauri::command]
async fn discover_tvs(state: State<'_, AppState>) -> Result<Vec<discovery::FoundTv>, String> {
    // If the TV has several addresses (Wi-Fi and cable) the already configured one is preferred.
    let preferred = state.cfg.lock().unwrap().active_ip();
    tauri::async_runtime::spawn_blocking(move || discovery::discover(Some(&preferred)))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn wake(state: State<'_, AppState>) -> Result<(), String> {
    let (tv_ip, mac) = {
        let cfg = state.cfg.lock().unwrap();
        (cfg.active_ip(), cfg.active().and_then(|t| t.mac.clone()))
    };
    let mac = mac.ok_or_else(|| i18n::t("mac_unset"))?;
    let mac = parse_mac(&mac)?;
    let mut packet = vec![0xFFu8; 6];
    for _ in 0..16 {
        packet.extend_from_slice(&mac);
    }
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    sock.set_broadcast(true).map_err(|e| e.to_string())?;

    // General broadcast and subnet broadcast (a /24 is assumed), ports 9 and 7.
    let mut targets = vec!["255.255.255.255".to_string()];
    if let Ok(ip) = tv_ip.parse::<std::net::Ipv4Addr>() {
        let o = ip.octets();
        targets.push(format!("{}.{}.{}.255", o[0], o[1], o[2]));
    }
    let mut sent = false;
    for t in &targets {
        for port in [9u16, 7] {
            sent |= sock.send_to(&packet, (t.as_str(), port)).is_ok();
        }
    }
    if !sent {
        return Err(i18n::t("wol_failed"));
    }
    state.monitor.set_waking(true);
    Ok(())
}

/// Last known status of the TV in use; changes arrive as `tv-status` events.
#[tauri::command]
fn get_status(state: State<'_, AppState>) -> monitor::Status {
    state.monitor.status()
}

// ---------------------------------------------------------------- panel next to the tray

static LAST_BLUR: Mutex<Option<Instant>> = Mutex::new(None);

fn place(w: &WebviewWindow, rect: Option<Rect>) {
    let scale = w.scale_factor().unwrap_or(1.0);
    let Ok(size) = w.outer_size() else { return };
    let (win_w, win_h) = (size.width as f64, size.height as f64);
    let margin = 8.0 * scale;

    let monitor = w.current_monitor().ok().flatten().or_else(|| w.primary_monitor().ok().flatten());
    let (mx, my, mw, mh) = match &monitor {
        Some(m) => (
            m.position().x as f64,
            m.position().y as f64,
            m.size().width as f64,
            m.size().height as f64,
        ),
        None => (0.0, 0.0, 1920.0, 1080.0),
    };

    let (mut x, mut y) = match rect {
        Some(r) => {
            let p = r.position.to_physical::<f64>(scale);
            let s = r.size.to_physical::<f64>(scale);
            (p.x + s.width / 2.0 - win_w / 2.0, p.y - win_h - margin)
        }
        // Without a reference icon: bottom-right corner, above the taskbar.
        None => (mx + mw - win_w - margin, my + mh - win_h - 56.0 * scale),
    };
    x = x.clamp(mx + margin, (mx + mw - win_w - margin).max(mx + margin));
    y = y.clamp(my + margin, (my + mh - win_h - margin).max(my + margin));
    let _ = w.set_position(PhysicalPosition::new(x as i32, y as i32));
}

fn show_panel(app: &AppHandle, rect: Option<Rect>) {
    let Some(w) = app.get_webview_window("main") else { return };
    place(&w, rect);
    let _ = w.show();
    let _ = w.set_focus();
    // The window's `set_focus` does not give keyboard focus to the web page:
    // without this the panel's text boxes do not receive keys.
    let webview: &tauri::Webview = w.as_ref();
    let _ = webview.set_focus();
    app.state::<AppState>().monitor.kick();
}

fn toggle_panel(app: &AppHandle, rect: Rect) {
    let Some(w) = app.get_webview_window("main") else { return };
    if w.is_visible().unwrap_or(false) {
        let _ = w.hide();
        return;
    }
    // Clicking the icon first takes focus away from the window (which hides):
    // without this check the panel would close and reopen immediately.
    let just_blurred = LAST_BLUR
        .lock()
        .unwrap()
        .map(|t| t.elapsed() < Duration::from_millis(300))
        .unwrap_or(false);
    if !just_blurred {
        show_panel(app, Some(rect));
    }
}

fn config_file(app: &tauri::App) -> PathBuf {
    app.path()
        .app_config_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("config.json")
}

fn main() {
    tauri::Builder::default()
        // Must be the first plugin: a second copy opens the first one's panel.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_panel(app, None);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .setup(|app| {
            let file = config_file(app);
            let (cfg, rewrite) = load_config(&file);
            // Without a pairing key the TV is not paired yet: on first run
            // the panel opens and starts the search by itself.
            let first_run = cfg.active().and_then(|t| t.client_key.as_ref()).is_none();
            i18n::set(&cfg.lang.clone().unwrap_or_else(i18n::system_lang));
            let mut s = ssap::Ssap::default();
            let (ip, key) = cfg.target();
            s.set_target(ip, key);
            app.manage(AppState {
                ssap: tokio::sync::Mutex::new(s),
                cfg: Mutex::new(cfg),
                file,
                monitor: monitor::Shared::default(),
            });
            tauri::async_runtime::spawn(monitor::run(app.handle().clone()));
            app.manage(update::Updates::default());
            tauri::async_runtime::spawn(update::run(app.handle().clone()));
            if rewrite {
                // migration: old single-TV format, or a plain-text key to encrypt
                let _ = app.state::<AppState>().persist();
            }

            let menu = build_menu(app.handle())?;

            TrayIconBuilder::with_id("main")
                .icon(app.default_window_icon().cloned().ok_or("icona mancante")?)
                .tooltip(i18n::t("tray_tooltip"))
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => show_panel(app, None),
                    "off" => {
                        let app = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let state = app.state::<AppState>();
                            let _ = do_power_off(&state).await;
                        });
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        rect,
                        ..
                    } = event
                    {
                        toggle_panel(tray.app_handle(), rect);
                    }
                })
                .build(app)?;
            if first_run {
                show_panel(app.handle(), None);
            }
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::Focused(false) if window.label() == "main" => {
                // When focus moves from the window to the webview, Windows generates
                // Focused(false) followed a few ms later by Focused(true). Hide only
                // if focus did not come back: it is a real click outside the panel.
                let w = window.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    if !w.is_focused().unwrap_or(false) {
                        *LAST_BLUR.lock().unwrap() = Some(Instant::now());
                        let _ = w.hide();
                    }
                });
            }
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                let _ = window.hide();
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            get_config, save_config, pair, tv_request, tv_button, wake, power_off, discover_tvs, unpair,
            add_tv, select_tv, reachable_tvs, tv_pointer, get_autostart, set_autostart, screenshot, reveal_file, send_file, set_language,
            get_status, update::get_update, update::install_update
        ])
        .run(tauri::generate_context!())
        .expect("error while starting the app");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `name` keeps the file of each test separate: tests run in parallel.
    fn load_from(name: &str, text: &str) -> (Config, bool) {
        let file = std::env::temp_dir().join(format!("tvtray-test-{name}.json"));
        fs::write(&file, text).unwrap();
        let out = load_config(&file);
        let _ = fs::remove_file(&file);
        out
    }

    #[test]
    fn explorer_gets_only_the_path_quoted() {
        let p = std::path::Path::new(r"C:\TV Screenshots\tv 1.jpg");
        assert_eq!(select_arg(p), r#"/select,"C:\TV Screenshots\tv 1.jpg""#);
    }

    /// Opens a real Explorer window: run by hand with the file in `TVTRAY_REVEAL`.
    #[test]
    #[ignore]
    fn live_reveal() {
        reveal_file(std::env::var("TVTRAY_REVEAL").unwrap()).unwrap();
    }

    #[test]
    fn a_blocked_folder_is_named_in_the_error() {
        use std::io::{Error, ErrorKind};
        let dir = std::path::Path::new("D:/shots");
        for kind in [ErrorKind::NotFound, ErrorKind::PermissionDenied] {
            assert!(save_error(dir, Error::from(kind)).contains("D:/shots"));
        }
        assert_eq!(save_error(dir, Error::other("disk full")), "disk full");
    }

    #[test]
    fn single_tv_format_becomes_the_active_profile() {
        let (cfg, rewrite) =
            load_from("legacy", r#"{ "ip": "192.168.0.50", "mac": "aa:bb:cc:dd:ee:ff", "client_key": "k1", "lang": "it" }"#);
        assert!(rewrite);
        assert_eq!(cfg.tvs.len(), 1);
        let tv = cfg.active().expect("an active TV");
        assert_eq!(tv.ip, "192.168.0.50");
        assert_eq!(tv.mac.as_deref(), Some("aa:bb:cc:dd:ee:ff"));
        assert_eq!(tv.client_key.as_deref(), Some("k1"));
        assert_eq!(cfg.lang.as_deref(), Some("it"));
    }

    #[test]
    fn unknown_active_id_falls_back_to_the_first_tv() {
        let (cfg, _) = load_from(
            "unknown-active",
            r#"{ "tvs": [ { "id": "a", "ip": "10.0.0.2" }, { "id": "b", "ip": "10.0.0.3" } ], "active": "gone" }"#,
        );
        assert_eq!(cfg.active.as_deref(), Some("a"));
    }

    #[test]
    fn empty_legacy_ip_means_no_tv() {
        let (cfg, _) = load_from("empty-ip", r#"{ "ip": "" }"#);
        assert!(cfg.tvs.is_empty() && cfg.active.is_none());
    }
}
