//! SSAP (WebSocket) client for LG webOS TVs.
//!
//! Each connection is owned by a background task ([`Session`]) that always reads
//! the socket: replies are matched to requests by id, so a slow command never holds
//! up the others, and volume, power state and disconnections are known as soon as
//! the TV reports them.

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    net::TcpStream,
    sync::{mpsc, oneshot, watch, Mutex},
    time::{interval_at, sleep, timeout, MissedTickBehavior},
};
use tokio_tungstenite::{
    connect_async_tls_with_config, tungstenite::Message, Connector, MaybeTlsStream, WebSocketStream,
};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Permission manifest (from lgtv2, MIT licence). Without it the TV answers 401.
const PAIRING: &str = include_str!("pairing.json");

/// Error messages that come from the TV start with this prefix:
/// they must not be retried, unlike transport errors.
const TV_ERR: &str = "TV: ";

/// Longest wait for the reply to a command.
const REPLY_WAIT: Duration = Duration::from_secs(8);
/// Longest wait for a message to be handed to the network.
const WRITE_WAIT: Duration = Duration::from_secs(3);
/// A TV that does not say its power state within this time is assumed to be on.
const POWER_WAIT: Duration = Duration::from_secs(2);

const SUB_VOLUME: &str = "sub_volume";
const SUB_POWER: &str = "sub_power";

fn tls() -> Result<Connector, String> {
    // The TV uses a self-signed certificate: acceptance is limited to the LAN
    // of the address configured by the user.
    let c = native_tls::TlsConnector::builder()
        .danger_accept_invalid_certs(true)
        .danger_accept_invalid_hostnames(true)
        .build()
        .map_err(|e| e.to_string())?;
    Ok(Connector::NativeTls(c))
}

async fn open(url: &str) -> Result<Ws, String> {
    // Nagle's algorithm is off: it delays small messages such as keys and pointer moves.
    let fut = connect_async_tls_with_config(url, None, true, Some(tls()?));
    let (ws, _) = timeout(Duration::from_secs(5), fut)
        .await
        .map_err(|_| crate::i18n::t("connect_timeout"))?
        .map_err(|e| e.to_string())?;
    Ok(ws)
}

/// Recent webOS firmware rejects the public test signature of the manifest
/// with "403 Pairing rejected: blacklisted certificate detected".
fn is_blacklisted(err: &str) -> bool {
    err.starts_with(TV_ERR) && err.contains("blacklisted certificate")
}

#[derive(Debug, PartialEq)]
enum RegisterError {
    /// The TV no longer accepts the saved key and is asking the user to pair again.
    Prompted,
    Failed(String),
}

impl From<String> for RegisterError {
    fn from(e: String) -> Self {
        Self::Failed(e)
    }
}

/// With `interactive` unset, a pairing prompt on the TV is reported instead of awaited.
async fn register(ws: &mut Ws, key: &Option<String>, unsigned: bool, interactive: bool) -> Result<String, RegisterError> {
    let mut payload: Value = serde_json::from_str(PAIRING).map_err(|e| e.to_string())?;
    if unsigned {
        // Without "signed" and "signatures" the TV still pairs, granting the
        // unsigned permission list, which covers every command this app sends.
        if let Some(m) = payload["manifest"].as_object_mut() {
            m.remove("signatures");
            // Some permissions (installed apps, text input, pointer) are listed
            // only inside "signed": move them to the top-level list, the only
            // one the TV reads without a signature.
            let extra = m
                .remove("signed")
                .and_then(|s| s.get("permissions").cloned())
                .and_then(|p| p.as_array().cloned())
                .unwrap_or_default();
            if let Some(list) = m.get_mut("permissions").and_then(Value::as_array_mut) {
                for p in extra {
                    if !list.contains(&p) {
                        list.push(p);
                    }
                }
            }
        }
    }
    if let Some(k) = key {
        payload["client-key"] = json!(k);
    }
    let msg = json!({ "type": "register", "id": "register_0", "payload": payload });
    ws.send(msg.to_string().into()).await.map_err(|e| e.to_string())?;

    // On the first pairing the user must accept the prompt on the TV.
    let wait = if interactive { 60 } else { 10 };
    let fut = async {
        while let Some(m) = ws.next().await {
            let m = m.map_err(|e| e.to_string())?;
            let Message::Text(t) = m else { continue };
            let v: Value = serde_json::from_str(t.as_ref()).map_err(|e| e.to_string())?;
            if v["id"].as_str() != Some("register_0") {
                continue;
            }
            match v["type"].as_str() {
                Some("registered") => {
                    return Ok(v["payload"]["client-key"].as_str().unwrap_or_default().to_string())
                }
                Some("error") => return Err(format!("{TV_ERR}{}", v["error"]).into()),
                // "response": prompt shown on the TV
                _ if !interactive && v["payload"]["pairingType"] == "PROMPT" => return Err(RegisterError::Prompted),
                _ => {}
            }
        }
        Err(crate::i18n::t("pairing_closed").into())
    };
    timeout(Duration::from_secs(wait), fut)
        .await
        .map_err(|_| crate::i18n::t("pairing_expired"))?
}

// ---------------------------------------------------------------- live state

/// What the TV has reported on a connection so far.
#[derive(Clone, Debug, PartialEq)]
pub struct Live {
    /// False once the connection is lost; it never becomes true again.
    pub alive: bool,
    /// False in standby (the TV may keep the network on); `None` until known.
    pub on: Option<bool>,
    pub volume: Option<i64>,
    pub muted: Option<bool>,
}

/// Same rules as aiowebostv: the state names a TV that is off, or `processing`
/// says that it is on its way there.
fn is_on(p: &Value) -> bool {
    if matches!(p["state"].as_str(), Some("Power Off" | "Suspend" | "Active Standby")) {
        return false;
    }
    let processing = p["processing"].as_str().unwrap_or_default().to_lowercase();
    !["power off", "active standby", "suspend"].iter().any(|s| processing.contains(s))
}

/// The volume payload changed across webOS versions; an update may be partial.
fn read_volume(p: &Value, live: &mut Live) {
    let v = if p["volumeStatus"].is_object() { &p["volumeStatus"] } else { p };
    if let Some(n) = v["volume"].as_i64() {
        live.volume = Some(n);
    }
    if let Some(m) = ["muteStatus", "muted", "mute"].iter().find_map(|k| v[*k].as_bool()) {
        live.muted = Some(m);
    }
}

// ---------------------------------------------------------------- session

#[derive(Debug, PartialEq)]
pub enum ReqError {
    /// The message never left the PC: sending it again is safe.
    NotSent(String),
    /// The TV answered with an error.
    Tv(String),
    /// Sent, but the connection closed before the reply: it may have been carried out.
    Lost(String),
    /// Sent, but no reply came in time: it may have been carried out.
    Timeout(String),
}

impl From<ReqError> for String {
    fn from(e: ReqError) -> Self {
        match e {
            ReqError::NotSent(m) | ReqError::Tv(m) | ReqError::Lost(m) | ReqError::Timeout(m) => m,
        }
    }
}

type Reply = oneshot::Sender<Result<Value, ReqError>>;

struct Request {
    uri: String,
    payload: Value,
    reply: Reply,
}

/// A TV that loses power does not close the connection: only its silence shows it.
#[derive(Clone, Copy)]
struct Heartbeat {
    ping_every: Duration,
    /// Silence after which the connection is dead. A busy TV can take over 3 s to answer a ping.
    max_silence: Duration,
}

const HEARTBEAT: Heartbeat =
    Heartbeat { ping_every: Duration::from_secs(3), max_silence: Duration::from_secs(8) };

/// Handle to an open connection. The connection closes when the last clone is dropped.
#[derive(Clone)]
pub struct Session {
    tx: mpsc::UnboundedSender<Request>,
    live: watch::Receiver<Live>,
    pointer: Arc<Mutex<Option<mpsc::UnboundedSender<PointerMsg>>>>,
}

impl Session {
    /// Takes over a registered connection.
    fn start(ws: Ws, beat: Heartbeat) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let (live_tx, live) = watch::channel(Live { alive: true, on: None, volume: None, muted: None });
        tokio::spawn(run_session(ws, rx, live_tx, beat));
        Session { tx, live, pointer: Arc::default() }
    }

    pub fn is_alive(&self) -> bool {
        self.live.borrow().alive
    }

    /// The live state, to read or to wait on.
    pub fn live(&self) -> watch::Receiver<Live> {
        self.live.clone()
    }

    pub async fn request(&self, uri: &str, payload: Value) -> Result<Value, ReqError> {
        let closed = || crate::i18n::t("conn_closed");
        let (reply, answer) = oneshot::channel();
        self.tx
            .send(Request { uri: uri.to_string(), payload, reply })
            .map_err(|_| ReqError::NotSent(closed()))?;
        match timeout(REPLY_WAIT, answer).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err(ReqError::Lost(closed())),
            Err(_) => Err(ReqError::Timeout(crate::i18n::t("tv_timeout"))),
        }
    }

    /// Simulates a remote-control key (UP, DOWN, LEFT, RIGHT, ENTER, BACK, HOME, ...).
    pub async fn button(&self, name: &str) -> Result<(), ReqError> {
        self.pointer_send(format!("type:button\nname:{name}\n\n")).await
    }

    /// Relative pointer movement (like the Magic Remote).
    pub async fn pointer_move(&self, dx: i32, dy: i32) -> Result<(), ReqError> {
        self.pointer_send(format!("type:move\ndx:{dx}\ndy:{dy}\n\n")).await
    }

    pub async fn pointer_click(&self) -> Result<(), ReqError> {
        self.pointer_send("type:click\n\n".to_string()).await
    }

    pub async fn pointer_scroll(&self, dy: i32) -> Result<(), ReqError> {
        self.pointer_send(format!("type:scroll\ndx:0\ndy:{dy}\n\n")).await
    }

    /// Sends a message on the input socket, opening it if needed.
    async fn pointer_send(&self, text: String) -> Result<(), ReqError> {
        let mut pointer = self.pointer.lock().await;
        for _ in 0..2 {
            if pointer.as_ref().is_none_or(|p| p.is_closed()) {
                let r = self
                    .request("ssap://com.webos.service.networkinput/getPointerInputSocket", json!({}))
                    .await?;
                let url = r["socketPath"].as_str().ok_or_else(|| ReqError::Tv(crate::i18n::t("no_socket")))?;
                let ws = open(url).await.map_err(ReqError::Lost)?;
                let (tx, rx) = mpsc::unbounded_channel();
                tokio::spawn(run_pointer(ws, rx));
                *pointer = Some(tx);
            }
            let (done, written) = oneshot::channel();
            let sent = pointer.as_ref().is_some_and(|p| p.send(PointerMsg { text: text.clone(), done }).is_ok());
            if sent && written.await.is_ok() {
                return Ok(());
            }
            *pointer = None; // reopens the socket and retries
        }
        Err(ReqError::Lost(crate::i18n::t("pointer_failed")))
    }
}

async fn run_session(
    ws: Ws,
    mut rx: mpsc::UnboundedReceiver<Request>,
    live: watch::Sender<Live>,
    beat: Heartbeat,
) {
    let (mut sink, mut stream) = ws.split();
    let mut pending: HashMap<String, Reply> = HashMap::new();
    let mut counter = 0u64;
    let mut heard = Instant::now();
    let mut ping = interval_at(tokio::time::Instant::now() + beat.ping_every, beat.ping_every);
    ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let power_wait = sleep(POWER_WAIT);
    tokio::pin!(power_wait);

    let mut open = true;
    for (id, uri) in [
        (SUB_POWER, "ssap://com.webos.service.tvpower/power/getPowerState"),
        (SUB_VOLUME, "ssap://audio/getVolume"),
    ] {
        let msg = json!({ "type": "subscribe", "id": id, "uri": uri, "payload": {} });
        open = open && matches!(timeout(WRITE_WAIT, sink.send(Message::text(msg.to_string()))).await, Ok(Ok(())));
    }

    while open {
        tokio::select! {
            req = rx.recv() => {
                let Some(Request { uri, payload, reply }) = req else { break }; // no handle left
                counter += 1;
                let id = format!("req_{counter}");
                let msg = json!({ "type": "request", "id": id, "uri": uri, "payload": payload });
                match timeout(WRITE_WAIT, sink.send(Message::text(msg.to_string()))).await {
                    Ok(Ok(())) => {
                        pending.retain(|_, r| !r.is_closed()); // requests that timed out
                        pending.insert(id, reply);
                    }
                    Ok(Err(e)) => {
                        let _ = reply.send(Err(ReqError::NotSent(e.to_string())));
                        open = false;
                    }
                    Err(_) => {
                        let _ = reply.send(Err(ReqError::Lost(crate::i18n::t("conn_closed"))));
                        open = false;
                    }
                }
            }
            msg = stream.next() => {
                heard = Instant::now();
                match msg {
                    Some(Ok(Message::Text(t))) => {
                        if let Ok(v) = serde_json::from_str::<Value>(t.as_ref()) {
                            on_message(v, &mut pending, &live);
                        }
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => open = false,
                    Some(Ok(_)) => {}
                }
            }
            _ = ping.tick() => {
                open = heard.elapsed() < beat.max_silence
                    && matches!(timeout(WRITE_WAIT, sink.send(Message::Ping(Vec::new()))).await, Ok(Ok(())));
            }
            _ = &mut power_wait, if live.borrow().on.is_none() => {
                live.send_modify(|l| l.on = Some(true));
            }
        }
    }

    live.send_modify(|l| l.alive = false);
    rx.close();
    while let Ok(req) = rx.try_recv() {
        let _ = req.reply.send(Err(ReqError::NotSent(crate::i18n::t("conn_closed"))));
    }
    // Dropping `pending` fails the requests still waiting for a reply.
    let _ = timeout(Duration::from_millis(500), sink.close()).await;
}

/// Hands a message from the TV to the request or subscription it belongs to.
fn on_message(mut v: Value, pending: &mut HashMap<String, Reply>, live: &watch::Sender<Live>) {
    let failed = v["type"] == "error";
    let id = v["id"].as_str().unwrap_or_default().to_string();
    let payload = v["payload"].take();
    match id.as_str() {
        SUB_VOLUME if !failed => {
            live.send_if_modified(|l| {
                let before = l.clone();
                read_volume(&payload, l);
                *l != before
            });
        }
        SUB_POWER => {
            // Older TVs do not report the power state: while connected they are on.
            let on = Some(failed || is_on(&payload));
            live.send_if_modified(|l| std::mem::replace(&mut l.on, on) != on);
        }
        _ => {
            if let Some(reply) = pending.remove(&id) {
                let _ = reply.send(if failed {
                    Err(ReqError::Tv(format!("{TV_ERR}{}", v["error"])))
                } else {
                    Ok(payload)
                });
            }
        }
    }
}

struct PointerMsg {
    text: String,
    /// Dropped without a value if the message could not be written.
    done: oneshot::Sender<()>,
}

/// Owns the input socket. It is read as well, although the TV says nothing on it:
/// otherwise a closed socket would swallow the next keys.
async fn run_pointer(ws: Ws, mut rx: mpsc::UnboundedReceiver<PointerMsg>) {
    let (mut sink, mut stream) = ws.split();
    loop {
        tokio::select! {
            msg = rx.recv() => {
                let Some(PointerMsg { text, done }) = msg else { break };
                match timeout(WRITE_WAIT, sink.send(Message::text(text))).await {
                    Ok(Ok(())) => { let _ = done.send(()); }
                    _ => break,
                }
            }
            msg = stream.next() => {
                if matches!(msg, None | Some(Err(_)) | Some(Ok(Message::Close(_)))) {
                    break;
                }
            }
        }
    }
}

// ---------------------------------------------------------------- client

/// The TV in use and the connection to it.
#[derive(Default)]
pub struct Ssap {
    pub ip: String,
    pub client_key: Option<String>,
    /// True if the key changed and must be saved to disk.
    pub key_dirty: bool,
    /// The TV asked to pair again: only an explicit pairing may connect, or the
    /// prompt would keep appearing on the TV.
    pub needs_pairing: bool,
    /// Set once the TV has rejected the signed manifest, to skip it next time.
    unsigned: bool,
    session: Option<Session>,
}

impl Ssap {
    pub fn set_target(&mut self, ip: String, client_key: Option<String>) {
        if self.ip == ip && self.client_key == client_key {
            return; // e.g. only the name changed: the connection stays
        }
        self.ip = ip;
        self.client_key = client_key;
        self.needs_pairing = false;
        // Another TV may still accept the signed manifest (and grant more permissions).
        self.unsigned = false;
        self.session = None;
    }

    /// The last connection opened to this TV, possibly lost by now.
    pub fn current(&self) -> Option<&Session> {
        self.session.as_ref()
    }

    /// True if a connection can be opened without asking anything on the TV.
    pub fn can_connect(&self) -> bool {
        self.client_key.is_some() && !self.needs_pairing
    }

    /// The open connection, or a new one.
    pub async fn session(&mut self) -> Result<Session, String> {
        if let Some(s) = self.session.as_ref().filter(|s| s.is_alive()) {
            return Ok(s.clone());
        }
        if self.ip.trim().is_empty() {
            return Err(crate::i18n::t("tv_ip_unset"));
        }
        if !self.can_connect() {
            return Err(crate::i18n::t("needs_pairing"));
        }
        self.connect(false).await
    }

    /// Connects waiting for the user to accept the prompt on the TV, if it shows one.
    pub async fn pair(&mut self) -> Result<Session, String> {
        self.session = None;
        self.connect(true).await
    }

    async fn connect(&mut self, interactive: bool) -> Result<Session, String> {
        if self.ip.trim().is_empty() {
            return Err(crate::i18n::t("tv_ip_unset"));
        }
        let url = format!("wss://{}:3001", self.ip.trim());
        let mut ws = open(&url).await?;
        let mut res = register(&mut ws, &self.client_key, self.unsigned, interactive).await;
        if matches!(&res, Err(RegisterError::Failed(e)) if !self.unsigned && is_blacklisted(e)) {
            // The TV may close the socket after the rejection: retry on a new one.
            self.unsigned = true;
            ws = open(&url).await?;
            res = register(&mut ws, &self.client_key, true, interactive).await;
        }
        let key = match res {
            Ok(k) => k,
            Err(RegisterError::Prompted) => {
                self.needs_pairing = true;
                return Err(crate::i18n::t("needs_pairing"));
            }
            Err(RegisterError::Failed(e)) => return Err(e),
        };
        self.needs_pairing = false;
        if self.client_key.as_deref() != Some(key.as_str()) {
            self.client_key = Some(key);
            self.key_dirty = true;
        }
        let session = Session::start(ws, HEARTBEAT);
        self.session = Some(session.clone());
        Ok(session)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;
    use tokio_tungstenite::{accept_async, WebSocketStream};

    type Tv = WebSocketStream<TcpStream>;

    const FAST: Heartbeat =
        Heartbeat { ping_every: Duration::from_millis(50), max_silence: Duration::from_millis(200) };

    /// A connected pair: the app's socket and the fake TV's one.
    async fn sockets() -> (Ws, Tv) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let tv = async { accept_async(listener.accept().await.unwrap().0).await.unwrap() };
        let (app, tv) = tokio::join!(open(&url), tv);
        (app.unwrap(), tv)
    }

    /// Next text message received by the fake TV.
    async fn next_json(tv: &mut Tv) -> Value {
        loop {
            if let Message::Text(t) = tv.next().await.expect("open socket").unwrap() {
                return serde_json::from_str(t.as_ref()).unwrap();
            }
        }
    }

    async fn reply(tv: &mut Tv, id: &str, payload: Value) {
        let msg = json!({ "type": "response", "id": id, "payload": payload });
        tv.send(Message::text(msg.to_string())).await.unwrap();
    }

    async fn session() -> (Session, Tv) {
        let (app, mut tv) = sockets().await;
        let s = Session::start(app, HEARTBEAT);
        assert_eq!(next_json(&mut tv).await["id"], SUB_POWER);
        assert_eq!(next_json(&mut tv).await["id"], SUB_VOLUME);
        (s, tv)
    }

    async fn wait_live(s: &Session, cond: impl FnMut(&Live) -> bool) -> Live {
        let mut live = s.live();
        let res = timeout(Duration::from_secs(1), live.wait_for(cond)).await;
        let seen = res.expect("state reached in time").unwrap().clone();
        seen
    }

    #[tokio::test]
    async fn closing_an_idle_connection_is_noticed() {
        let (s, tv) = session().await;
        drop(tv);
        wait_live(&s, |l| !l.alive).await;
    }

    #[tokio::test]
    async fn a_silent_tv_is_noticed_by_the_heartbeat() {
        let (app, _tv) = sockets().await; // never read: it does not answer the pings
        let s = Session::start(app, FAST);
        wait_live(&s, |l| !l.alive).await;
    }

    #[tokio::test]
    async fn a_tv_that_answers_pings_stays_connected() {
        let (app, mut tv) = sockets().await;
        let s = Session::start(app, FAST);
        tokio::spawn(async move { while let Some(Ok(_)) = tv.next().await {} });
        sleep(Duration::from_millis(600)).await;
        assert!(s.is_alive());
    }

    #[tokio::test]
    async fn volume_and_power_arrive_while_a_request_is_pending() {
        let (s, mut tv) = session().await;
        let waiting = tokio::spawn({
            let s = s.clone();
            async move { s.request("ssap://slow", json!({})).await }
        });
        let id = next_json(&mut tv).await["id"].as_str().unwrap().to_string();
        reply(&mut tv, SUB_VOLUME, json!({ "volumeStatus": { "volume": 7, "muteStatus": true } })).await;
        reply(&mut tv, SUB_POWER, json!({ "state": "Active Standby" })).await;
        let l = wait_live(&s, |l| l.on.is_some() && l.volume.is_some()).await;
        assert_eq!((l.on, l.volume, l.muted), (Some(false), Some(7), Some(true)));
        reply(&mut tv, &id, json!({ "ok": 1 })).await;
        assert_eq!(waiting.await.unwrap().unwrap()["ok"], 1);
    }

    #[tokio::test]
    async fn a_slow_request_does_not_block_the_next_one() {
        let (s, mut tv) = session().await;
        let slow = tokio::spawn({
            let s = s.clone();
            async move { s.request("ssap://slow", json!({})).await }
        });
        assert_eq!(next_json(&mut tv).await["uri"], "ssap://slow");
        let (fast, _) = tokio::join!(s.request("ssap://fast", json!({})), async {
            let id = next_json(&mut tv).await["id"].as_str().unwrap().to_string();
            reply(&mut tv, &id, json!({ "fast": true })).await;
        });
        assert_eq!(fast.unwrap()["fast"], true);
        assert!(!slow.is_finished());
    }

    #[tokio::test]
    async fn only_unsent_requests_are_reported_as_such() {
        let (s, mut tv) = session().await;
        let (res, _) = tokio::join!(s.request("ssap://system/turnOff", json!({})), async move {
            next_json(&mut tv).await;
            drop(tv); // carried out, but the connection closes before the reply
        });
        assert!(matches!(res, Err(ReqError::Lost(_))), "{res:?}");
        wait_live(&s, |l| !l.alive).await;
        let res = s.request("ssap://audio/volumeUp", json!({})).await;
        assert!(matches!(res, Err(ReqError::NotSent(_))), "{res:?}");
    }

    #[tokio::test]
    async fn a_background_connection_does_not_wait_for_a_pairing_prompt() {
        let (mut app, mut tv) = sockets().await;
        let key = Some("revoked".to_string());
        let (res, _) = tokio::join!(register(&mut app, &key, true, false), async {
            next_json(&mut tv).await;
            reply(&mut tv, "register_0", json!({ "pairingType": "PROMPT", "returnValue": true })).await;
        });
        assert_eq!(res, Err(RegisterError::Prompted));
    }

    #[test]
    fn power_states() {
        for p in [
            json!({ "state": "Active Standby" }),
            json!({ "state": "Suspend" }),
            json!({ "state": "Active", "processing": "Request Power Off" }),
        ] {
            assert!(!is_on(&p), "{p}");
        }
        for p in [json!({ "state": "Active" }), json!({ "state": "Screen Off" }), json!({ "state": "Screen Saver" })] {
            assert!(is_on(&p), "{p}");
        }
    }

    #[test]
    fn older_volume_payload_and_partial_updates() {
        let mut l = Live { alive: true, on: None, volume: None, muted: None };
        read_volume(&json!({ "volume": 12, "muted": false }), &mut l);
        read_volume(&json!({ "muted": true }), &mut l);
        assert_eq!((l.volume, l.muted), (Some(12), Some(true)));
    }
}
