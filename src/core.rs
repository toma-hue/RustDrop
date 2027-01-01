//! Every decision RustDrop takes, with no radio, process or window in it, so it can be tested offline.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const START: Duration = Duration::from_secs(45);
const WAIT: Duration = Duration::from_secs(120);
const RETRY: Duration = Duration::from_secs(30);
const OFFLINE: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
pub enum Phase {
    #[default]
    Off,
    Starting,
    Joining,
    On,
    Stopping,
}

/// What Windows is connected to when RustDrop starts.
#[derive(Debug, Serialize, Deserialize)]
pub enum Wifi {
    Name(String),
    /// No Wi-Fi to lose (cable, or already offline).
    None,
    /// Connected, but Windows will not say to what.
    Hidden,
}

#[derive(Serialize, Deserialize)]
pub enum Msg {
    On(Wifi),
    Off,
    /// Quick Share on or off.
    Android(bool),
    Add(Vec<PathBuf>),
    Clear,
    Send(String),
    Answer(bool),
    Cancel,
    Quit,
    /// From either engine: ids that start with "q:" are Quick Share's.
    Engine(Value),
    EngineDied,
    Radio(Value),
    /// Whether Windows has internet; also the clock.
    Tick(bool),
}

#[derive(Debug, PartialEq)]
pub enum Action {
    Radio(Value),
    Engine(Value),
    Quick(Value),
    StartQuick,
    StopQuick,
    StartEngine,
    StopEngine,
    Show,
    /// Files that came from outside.
    Mark(Vec<PathBuf>),
    Notify { title: String, body: String, open: PathBuf },
    Exit,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub to: String,
    pub state: String,
    /// Four digits that both screens show. Only Quick Share has them.
    pub code: String,
    pub done: u64,
    pub total: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Ask {
    pub id: String,
    pub sender: String,
    pub files: Vec<String>,
    pub code: String,
    pub total: u64,
}

/// What the window shows.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct View {
    /// Quick Share is on. It uses the network this PC is already on.
    pub android: bool,
    pub phase: Phase,
    /// Internet stays up during transfers.
    pub shared: bool,
    pub note: String,
    pub peers: Vec<(String, String)>,
    pub files: Vec<PathBuf>,
    pub job: Option<Job>,
    pub asks: Vec<Ask>,
    pub incoming: Option<(String, u64, u64)>,
    pub received: Vec<PathBuf>,
}

pub struct Core {
    pub view: View,
    out: Vec<Action>,
    radio: Value,
    ssid: Option<String>,
    online: bool,
    deadline: Instant,
    wake_at: Instant,
    touch_at: Instant,
    lost_at: Option<Instant>,
    error_cleared: bool,
    sent: u32,
    beacon: bool,
    quitting: bool,
}

pub fn android(id: &str) -> bool {
    id.starts_with("q:")
}

fn order(id: &str, command: Value) -> Action {
    if android(id) { Action::Quick(command) } else { Action::Engine(command) }
}

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_owned()
}

/// What a click on the notification opens. Anything that could run as a program is only shown in its folder.
pub fn target(files: &[PathBuf]) -> PathBuf {
    const OPENABLE: &[&str] = &[
        "jpg", "jpeg", "png", "gif", "heic", "heif", "webp", "bmp", "tif", "tiff", "mp4", "mov", "m4v", "mp3", "m4a",
        "wav", "aac", "pdf", "txt", "csv", "docx", "xlsx", "pptx", "zip",
    ];
    match files {
        [one] if one.extension().is_some_and(|e| OPENABLE.iter().any(|o| e.eq_ignore_ascii_case(o))) => one.clone(),
        [first, ..] => first.parent().unwrap_or(Path::new("")).into(),
        [] => PathBuf::new(),
    }
}

pub fn summary(files: &[PathBuf]) -> String {
    match files {
        [one] => one.file_name().unwrap_or_default().to_string_lossy().into(),
        _ => format!("{} items", files.len()),
    }
}

impl Core {
    pub fn new(now: Instant) -> Self {
        Core {
            view: View::default(),
            out: vec![],
            radio: Value::Null,
            ssid: None,
            online: false,
            deadline: now,
            wake_at: now,
            touch_at: now,
            lost_at: None,
            error_cleared: false,
            sent: 0,
            beacon: false,
            quitting: false,
        }
    }

    pub fn handle(&mut self, msg: Msg, now: Instant) -> Vec<Action> {
        match msg {
            Msg::On(wifi) if self.view.phase == Phase::Off => self.on(wifi, now),
            Msg::On(_) => {}
            Msg::Off => self.off("", now),
            Msg::Android(on) => self.quick(on),
            Msg::Add(paths) => {
                let (files, other): (Vec<_>, Vec<_>) = paths.into_iter().partition(|p| p.is_file());
                if !other.is_empty() {
                    self.view.note = "Folders can't be sent. Compress them to a ZIP first.".into();
                }
                for f in files {
                    if !self.view.files.contains(&f) {
                        self.view.files.push(f);
                    }
                }
                // Quick Share costs nothing, so phones are looked for right away. AirDrop waits for its switch.
                if !self.view.files.is_empty() {
                    self.quick(true);
                }
                self.out.push(Action::Show);
            }
            Msg::Clear => self.view.files.clear(),
            Msg::Send(peer) => self.send(peer),
            Msg::Answer(accept) => {
                if !self.view.asks.is_empty() {
                    let ask = self.view.asks.remove(0);
                    self.out.push(order(&ask.id, json!({"do": "answer", "id": ask.id, "accept": accept})));
                    if accept {
                        self.view.incoming = Some((ask.id, 0, ask.total));
                    } else if !android(&ask.id) {
                        self.finished(false, now);
                    }
                }
            }
            Msg::Cancel => {
                if let Some(j) = &self.view.job {
                    self.out.push(order(&j.id, json!({"do": "cancel", "id": j.id})));
                }
            }
            Msg::Quit => {
                self.quitting = true;
                self.quick(false);
                self.off("", now);
                if self.view.phase == Phase::Off {
                    self.out.push(Action::Exit);
                }
            }
            Msg::Engine(e) => self.engine(e, now),
            Msg::EngineDied => self.off("AirDrop stopped unexpectedly. Turn it on again.", now),
            Msg::Radio(state) => self.radio = state,
            Msg::Tick(online) => self.online = online,
        }
        self.step(now);
        let beacon = self.view.android && !self.view.files.is_empty();
        if beacon != self.beacon {
            self.beacon = beacon;
            if self.view.android {
                self.out.push(Action::Quick(json!({"do": "look", "on": beacon})));
            }
        }
        std::mem::take(&mut self.out)
    }

    /// Something is going on over AirDrop.
    fn busy(&self) -> bool {
        let v = &self.view;
        v.job.as_ref().is_some_and(|j| !android(&j.id))
            || v.incoming.as_ref().is_some_and(|i| !android(&i.0))
            || v.asks.iter().any(|a| !android(&a.id))
    }

    /// Drops everything that belongs to one of the two engines.
    fn forget(&mut self, which: bool) {
        let v = &mut self.view;
        for ask in v.asks.extract_if(.., |a| android(&a.id) == which) {
            self.out.push(order(&ask.id, json!({"do": "answer", "id": ask.id, "accept": false})));
        }
        v.peers.retain(|(id, _)| android(id) != which);
        v.job.take_if(|j| android(&j.id) == which);
        v.incoming.take_if(|i| android(&i.0) == which);
    }

    fn quick(&mut self, on: bool) {
        if on == self.view.android {
            return;
        }
        self.view.note.clear();
        if !on {
            self.forget(true);
            self.beacon = false;
        }
        self.view.android = on;
        self.out.push(if on { Action::StartQuick } else { Action::StopQuick });
    }

    /// Quick Share could not start.
    pub fn quick_failed(&mut self, why: &str) {
        self.forget(true);
        (self.view.android, self.beacon) = (false, false);
        self.view.note = format!("Android sharing didn't start: {why}");
    }

    fn radio(&mut self, command: Value) {
        self.out.push(Action::Radio(command));
    }

    fn on(&mut self, wifi: Wifi, now: Instant) {
        if self.radio["radio"].is_null() {
            self.view.note = "nekodrop isn't installed, or its service isn't running.".into();
            return;
        }
        self.view.note.clear();
        self.view.received.clear();
        self.out.push(Action::StartEngine);
        self.radio(json!({"do": "client-open"}));
        if self.radio["mode"] == "concurrent" && self.radio["wifi"] == "connected" {
            // RustDrop was closed abruptly while on: take over what is running instead of cutting it.
            self.ssid = Some(text(&self.radio, "ssid"));
            self.view.shared = true;
            return self.ready(now);
        }
        self.ssid = match wifi {
            Wifi::Name(n) => Some(n),
            Wifi::None => None,
            Wifi::Hidden => return self.on_demand("Windows didn't share the network name.", now),
        };
        self.view.shared = true;
        self.view.phase = Phase::Starting;
        self.deadline = now + START;
        self.radio(json!({"do": "mode", "mode": "concurrent"}));
        // Start without a network: nekodrop joins a WPA/WPA2 mixed router only when asked by name.
        self.radio(json!({"do": "wifi-disconnect"}));
    }

    /// Plan B: Windows loses Wi-Fi, but only until this one transfer is over.
    fn on_demand(&mut self, why: &str, now: Instant) {
        self.view.shared = false;
        self.view.note = format!("{why} Internet is paused for this transfer only.");
        self.view.phase = Phase::Starting;
        self.deadline = now + START;
        self.wake_at = now;
        self.radio(json!({"do": "mode", "mode": "ondemand"}));
    }

    fn off(&mut self, why: &str, now: Instant) {
        if matches!(self.view.phase, Phase::Off | Phase::Stopping) {
            return;
        }
        if !why.is_empty() {
            self.view.note = why.into();
        }
        self.forget(false);
        self.view.phase = Phase::Stopping;
        self.deadline = now + START;
        self.out.push(Action::StopEngine);
        self.radio(json!({"do": "mode", "mode": "off"}));
    }

    fn step(&mut self, now: Instant) {
        let radio = text(&self.radio, "radio");
        let mode = text(&self.radio, "mode");
        let fell_back = text(&self.radio, "effectiveMode") != "concurrent";
        match self.view.phase {
            Phase::Off => {}
            Phase::Starting if self.view.shared => {
                if mode == "concurrent" && fell_back {
                    self.on_demand("This card can't keep Wi-Fi on right now.", now);
                } else if mode == "concurrent" && radio == "on" {
                    if let Some(ssid) = self.ssid.clone() {
                        self.view.phase = Phase::Joining;
                        self.error_cleared = text(&self.radio, "wifiError").is_empty();
                        self.radio(json!({"do": "wifi-connect", "ssid": ssid}));
                    } else {
                        self.ready(now);
                    }
                } else if now > self.deadline {
                    self.on_demand("Wi-Fi sharing didn't start.", now);
                }
            }
            Phase::Joining => {
                let error = text(&self.radio, "wifiError");
                self.error_cleared |= error.is_empty();
                if radio == "on" && self.radio["wifi"] == "connected" && self.online {
                    self.ready(now);
                } else if fell_back || self.error_cleared && !error.is_empty() || now > self.deadline {
                    self.on_demand("Couldn't keep Wi-Fi connected.", now);
                }
            }
            Phase::Starting => {
                if mode == "ondemand" && radio == "on" {
                    self.ready(now);
                } else if now > self.deadline {
                    self.off("AirDrop didn't start. Wi-Fi is coming back.", now);
                } else if mode == "ondemand" && matches!(radio.as_str(), "off" | "error") && now >= self.wake_at {
                    self.wake_at = now + Duration::from_secs(5);
                    self.radio(json!({"do": "wake"}));
                }
            }
            Phase::On if self.view.shared => {
                let fine = self.ssid.is_none() || self.online && !fell_back;
                if fine {
                    self.lost_at = None;
                } else if now.duration_since(*self.lost_at.get_or_insert(now)) > OFFLINE && !self.busy() {
                    self.off("Internet dropped, so RustDrop turned itself off.", now);
                }
            }
            Phase::On => {
                if self.busy() {
                    self.deadline = self.deadline.max(now + RETRY);
                }
                if now > self.deadline {
                    self.off("Turned off by itself so Wi-Fi can come back.", now);
                } else if now >= self.touch_at {
                    self.touch_at = now + Duration::from_secs(20);
                    self.radio(json!({"do": "touch"}));
                }
            }
            Phase::Stopping => {
                let done = radio == "off" && mode == "off";
                if done || now > self.deadline {
                    if !done {
                        self.view.note = "The Wi-Fi card didn't confirm. Check your connection.".into();
                    }
                    self.view.phase = Phase::Off;
                    if self.quitting {
                        self.out.push(Action::Exit);
                    }
                }
            }
        }
    }

    fn ready(&mut self, now: Instant) {
        self.view.phase = Phase::On;
        self.deadline = now + WAIT;
        self.lost_at = None;
        // Sends the Bluetooth beacon too; without it an iPhone never lists this PC.
        self.out.push(Action::Engine(json!({"do": "look", "on": true})));
    }

    fn send(&mut self, peer: String) {
        let Some((_, name)) = self.view.peers.iter().find(|(id, _)| *id == peer) else { return };
        if self.view.job.is_some() || self.view.files.is_empty() {
            return;
        }
        self.sent += 1;
        let id = format!("{}s{}", if android(&peer) { "q:" } else { "" }, self.sent);
        self.view.note.clear();
        self.view.job =
            Some(Job { id: id.clone(), to: name.clone(), state: "asking".into(), code: String::new(), done: 0, total: 0 });
        self.out.push(order(&id, json!({"do": "send", "id": id, "peer": peer, "files": self.view.files})));
    }

    /// Internet comes back right after a transfer, unless it never left.
    fn finished(&mut self, ok: bool, now: Instant) {
        if self.view.shared || self.busy() {
            return;
        }
        if ok {
            self.off("", now);
        } else {
            self.deadline = now + RETRY;
        }
    }

    fn engine(&mut self, e: Value, now: Instant) {
        let id = text(&e, "id");
        let quick = android(&id);
        if if quick { !self.view.android } else { matches!(self.view.phase, Phase::Off | Phase::Stopping) } {
            return; // late news from an engine that is off
        }
        match e["event"].as_str().unwrap_or_default() {
            "peer" => {
                self.view.peers.retain(|(i, _)| *i != id);
                self.view.peers.push((id, text(&e, "name")));
            }
            "peer_gone" => self.view.peers.retain(|(i, _)| *i != id),
            "asked" => {
                self.view.asks.push(Ask {
                    id,
                    sender: text(&e, "sender"),
                    files: e["files"].as_array().into_iter().flatten().map(|f| text(f, "name")).collect(),
                    code: text(&e, "code"),
                    total: e["total"].as_u64().unwrap_or(0),
                });
                self.out.push(Action::Show);
            }
            "answered" if e["how"] != "accepted" => self.view.asks.retain(|a| a.id != id),
            "incoming" => {
                self.view.incoming = Some((id, e["done"].as_u64().unwrap_or(0), e["total"].as_u64().unwrap_or(0)))
            }
            "stored" => {
                self.view.incoming.take_if(|i| android(&i.0) == quick);
                let folder = text(&e, "folder");
                let folder = Path::new(folder.strip_prefix(r"\\?\").unwrap_or(&folder));
                let names = e["names"].as_array().into_iter().flatten().filter_map(Value::as_str);
                let files: Vec<PathBuf> = names.map(|n| folder.join(n)).collect();
                self.view.note.clear();
                self.view.received = files.clone();
                self.out.push(Action::Mark(files.clone()));
                self.out.push(Action::Notify {
                    title: "Received".into(),
                    body: summary(&files),
                    open: target(&files),
                });
                if !quick {
                    self.finished(true, now);
                }
            }
            "quiet" => {
                self.view.note = "Bluetooth is off. Turn it on so Android phones can show up.".into();
            }
            "lost" => {
                self.view.incoming.take_if(|i| android(&i.0) == quick);
                self.view.note = "The transfer was interrupted. Try again.".into();
                if !quick {
                    self.finished(false, now);
                }
            }
            "send" => {
                let Some(job) = self.view.job.as_mut().filter(|j| j.id == id) else { return };
                job.state = text(&e, "state");
                job.done = e["done"].as_u64().unwrap_or(job.done);
                job.total = e["total"].as_u64().unwrap_or(job.total);
                job.code = e["code"].as_str().unwrap_or(&job.code).into();
                let to = job.to.clone();
                let note = match job.state.as_str() {
                    "sent" => format!("Sent to {to}"),
                    "declined" => format!("{to} declined"),
                    "cancelled" => "Canceled".into(),
                    "failed" | "refused" => format!("Couldn't send ({}). Try again.", text(&e, "reason")),
                    _ => return,
                };
                let ok = job.state == "sent";
                self.view.note = note;
                self.view.job = None;
                if ok {
                    let files = std::mem::take(&mut self.view.files);
                    self.out.push(Action::Notify {
                        title: self.view.note.clone(),
                        body: summary(&files),
                        open: target(&files),
                    });
                }
                if !quick {
                    self.finished(ok, now);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Sim {
        core: Core,
        now: Instant,
    }

    impl Sim {
        fn new() -> Self {
            let now = Instant::now();
            let mut s = Sim { core: Core::new(now), now };
            s.radio("off", "off", "", "");
            s
        }
        fn go(&mut self, m: Msg) -> Vec<Action> {
            self.core.handle(m, self.now)
        }
        fn radio(&mut self, radio: &str, mode: &str, wifi: &str, error: &str) -> Vec<Action> {
            self.go(Msg::Radio(
                json!({"radio": radio, "mode": mode, "effectiveMode": mode, "wifi": wifi, "wifiError": error}),
            ))
        }
        fn later(&mut self, secs: u64, online: bool) -> Vec<Action> {
            self.now += Duration::from_secs(secs);
            self.go(Msg::Tick(online))
        }
        fn phase(&self) -> Phase {
            self.core.view.phase
        }
        /// On, with internet kept.
        fn shared() -> Self {
            let mut s = Sim::new();
            s.go(Msg::On(Wifi::Name("Casa".into())));
            s.radio("on", "concurrent", "", "");
            s.radio("on", "concurrent", "connected", "");
            s.later(1, true);
            assert_eq!(s.phase(), Phase::On);
            s
        }
        /// On, with internet cut.
        fn cut() -> Self {
            let mut s = Sim::new();
            s.go(Msg::On(Wifi::Hidden));
            assert!(s.radio("off", "ondemand", "", "").contains(&Action::Radio(json!({"do": "wake"}))));
            s.radio("on", "ondemand", "", "");
            assert_eq!(s.phase(), Phase::On);
            s
        }
        fn send(&mut self) {
            self.go(Msg::Engine(json!({"event": "peer", "id": "p", "name": "Telefon"})));
            self.go(Msg::Add(vec![file!().into()]));
            let out = self.go(Msg::Send("p".into()));
            assert!(out.iter().any(|a| matches!(a, Action::Engine(v) if v["do"] == "send" && v["peer"] == "p")));
        }
    }

    fn mode(out: &[Action], m: &str) -> bool {
        out.contains(&Action::Radio(json!({"do": "mode", "mode": m})))
    }

    #[test]
    fn keeps_internet_and_stays_on_after_a_transfer() {
        let mut s = Sim::new();
        assert!(mode(&s.go(Msg::On(Wifi::Name("Casa".into()))), "concurrent"));
        let out = s.radio("on", "concurrent", "", "unsupported-network:tkip-group");
        assert!(out.contains(&Action::Radio(json!({"do": "wifi-connect", "ssid": "Casa"}))));
        // The error left over from an earlier join must not count against this one.
        assert_eq!(s.phase(), Phase::Joining);
        s.radio("on", "concurrent", "connected", "");
        assert_eq!(s.phase(), Phase::Joining, "associated is not online yet");
        s.later(1, true);
        assert_eq!((s.phase(), s.core.view.shared), (Phase::On, true));
        s.send();
        s.go(Msg::Engine(json!({"event": "send", "id": "s1", "state": "sent"})));
        assert_eq!(s.phase(), Phase::On);
        assert!(s.core.view.files.is_empty() && s.core.view.job.is_none());
    }

    #[test]
    fn falls_back_when_the_router_is_refused_or_slow() {
        for timeout in [false, true] {
            let mut s = Sim::new();
            s.go(Msg::On(Wifi::Name("Casa".into())));
            s.radio("on", "concurrent", "", "");
            let out = if timeout { s.later(46, false) } else { s.radio("on", "concurrent", "", "parola") };
            assert!(mode(&out, "ondemand"));
            assert!(!s.core.view.shared);
        }
    }

    #[test]
    fn cut_internet_returns_after_sending_receiving_or_waiting() {
        let mut s = Sim::cut();
        s.send();
        assert!(mode(&s.go(Msg::Engine(json!({"event": "send", "id": "s1", "state": "sent"}))), "off"));
        s.radio("off", "off", "", "");
        assert_eq!(s.phase(), Phase::Off);

        let mut s = Sim::cut();
        s.go(Msg::Engine(json!({"event": "asked", "id": "r1", "sender": "Telefon", "files": [], "total": 9})));
        s.go(Msg::Answer(true));
        assert!(s.later(200, false).iter().all(|a| !matches!(a, Action::Radio(v) if v["do"] == "mode")), "mid-transfer");
        assert!(mode(&s.go(Msg::Engine(json!({"event": "stored", "id": "r1", "names": ["a.jpg"]}))), "off"));

        assert!(mode(&Sim::cut().later(121, false), "off"));
    }

    #[test]
    fn a_failed_send_leaves_time_to_retry_with_the_same_files() {
        let mut s = Sim::cut();
        s.send();
        s.go(Msg::Engine(json!({"event": "send", "id": "s1", "state": "failed", "reason": "gone"})));
        assert_eq!((s.phase(), s.core.view.files.len()), (Phase::On, 1));
        assert!(mode(&s.later(31, false), "off"));
    }

    #[test]
    fn gives_the_card_back_when_shared_internet_dies() {
        let mut s = Sim::shared();
        s.later(1, false);
        s.later(20, true);
        s.later(20, false);
        assert_eq!(s.phase(), Phase::On, "a short drop is tolerated");
        assert!(mode(&s.later(31, false), "off"));
    }

    #[test]
    fn nothing_is_accepted_without_a_yes() {
        let mut s = Sim::shared();
        let ask = json!({"event": "asked", "id": "r1", "sender": "X", "files": [{"name": "a"}], "total": 1});
        let out = s.go(Msg::Engine(ask.clone()));
        assert_eq!(out, [Action::Show]);
        assert_eq!(s.go(Msg::Answer(false)), [Action::Engine(json!({"do": "answer", "id": "r1", "accept": false}))]);
        s.go(Msg::Engine(ask));
        let out = s.go(Msg::Off);
        assert!(out.contains(&Action::Engine(json!({"do": "answer", "id": "r1", "accept": false}))));
    }

    #[test]
    fn quit_waits_for_the_card_to_go_back() {
        let mut s = Sim::shared();
        assert!(!s.go(Msg::Quit).contains(&Action::Exit));
        assert!(s.radio("off", "off", "", "").contains(&Action::Exit));
        assert!(Sim::new().go(Msg::Quit).contains(&Action::Exit));
    }

    #[test]
    fn a_restart_takes_over_a_running_connection() {
        let mut s = Sim::new();
        s.radio("on", "concurrent", "connected", "");
        let out = s.go(Msg::On(Wifi::None));
        assert!(!out.iter().any(|a| matches!(a, Action::Radio(v) if v["do"] != "client-open")), "{out:?}");
        assert_eq!((s.phase(), s.core.view.shared), (Phase::On, true));
        assert!(mode(&s.go(Msg::Off), "off"));
    }

    #[test]
    fn a_click_opens_documents_but_never_programs() {
        let open = |names: &[&str]| target(&names.iter().map(|n| Path::new(r"C:\d").join(n)).collect::<Vec<_>>());
        assert_eq!(open(&["a.JPG"]), Path::new(r"C:\d\a.JPG"));
        for risky in ["a.exe", "a.jpg.lnk", "a.html", "a", "a.ps1"] {
            assert_eq!(open(&[risky]), Path::new(r"C:\d"), "{risky}");
        }
        assert_eq!(open(&["a.jpg", "b.jpg"]), Path::new(r"C:\d"));
    }

    #[test]
    fn transfers_notify_only_when_they_succeed() {
        let notified = |out: &[Action]| out.iter().any(|a| matches!(a, Action::Notify { .. }));
        for (state, want) in [("sent", true), ("failed", false), ("declined", false)] {
            let mut s = Sim::shared();
            s.send();
            assert_eq!(notified(&s.go(Msg::Engine(json!({"event": "send", "id": "s1", "state": state})))), want);
        }
        let mut s = Sim::shared();
        let out = s.go(Msg::Engine(json!({"event": "stored", "folder": r"\\?\C:\d", "names": ["a.jpg"]})));
        let file = PathBuf::from(r"C:\d\a.jpg");
        assert!(out.contains(&Action::Mark(vec![file.clone()])));
        assert!(out.contains(&Action::Notify { title: "Received".into(), body: "a.jpg".into(), open: file }));
    }

    #[test]
    fn android_never_touches_the_wifi_card() {
        let mut s = Sim::new();
        let mut all = s.go(Msg::Add(vec![file!().into()]));
        assert!(all.contains(&Action::StartQuick) && all.contains(&Action::Quick(json!({"do": "look", "on": true}))));
        all.extend(s.go(Msg::Engine(json!({"event": "peer", "id": "q:a", "name": "Galaxy"}))));
        all.extend(s.go(Msg::Send("q:a".into())));
        assert!(all.iter().any(|a| matches!(a, Action::Quick(v) if v["do"] == "send" && v["id"] == "q:s1")));
        all.extend(s.go(Msg::Engine(json!({"event": "send", "id": "q:s1", "state": "asking", "code": "0042"}))));
        assert_eq!(s.core.view.job.as_ref().unwrap().code, "0042");
        let out = s.go(Msg::Engine(json!({"event": "send", "id": "q:s1", "state": "sent"})));
        assert!(out.contains(&Action::Quick(json!({"do": "look", "on": false}))), "the signal stops with the files");
        assert!(out.iter().any(|a| matches!(a, Action::Notify { .. })));
        all.extend(out);
        all.extend(s.go(Msg::Android(false)));
        assert!(all.iter().all(|a| !matches!(a, Action::Radio(_) | Action::Engine(_) | Action::StartEngine)), "{all:?}");
    }

    #[test]
    fn each_engine_ends_without_the_other() {
        let mut s = Sim::cut();
        s.go(Msg::Android(true));
        for id in ["p", "q:p"] {
            s.go(Msg::Engine(json!({"event": "peer", "id": id, "name": id})));
            s.go(Msg::Engine(json!({"event": "asked", "id": id, "sender": id, "files": [], "total": 1})));
        }
        s.go(Msg::Android(false));
        let left = |s: &Sim| (s.core.view.peers.clone(), s.core.view.asks.len());
        assert_eq!(left(&s), (vec![("p".into(), "p".into())], 1));
        s.go(Msg::Android(true));
        s.go(Msg::Engine(json!({"event": "asked", "id": "q:2", "sender": "x", "files": [], "total": 1})));
        s.go(Msg::Off);
        assert_eq!(s.core.view.asks[0].id, "q:2");
        // An Android transfer must not end the AirDrop session that an iPhone is waiting for.
        let mut s = Sim::cut();
        s.go(Msg::Android(true));
        let out = s.go(Msg::Engine(json!({"event": "stored", "id": "q:1", "folder": "C:/d", "names": ["a.jpg"]})));
        assert!(!mode(&out, "off"));
        s.go(Msg::Android(false));
        assert!(s.go(Msg::Engine(json!({"event": "stored", "id": "q:1", "names": ["a.jpg"]}))).is_empty(), "late");
    }

    #[test]
    fn missing_service_changes_nothing() {
        let now = Instant::now();
        let mut c = Core::new(now);
        assert!(c.handle(Msg::On(Wifi::None), now).is_empty());
        assert!(c.view.note.contains("nekodrop"));
    }
}
