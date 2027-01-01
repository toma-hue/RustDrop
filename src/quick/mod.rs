//! Quick Share for Android phones, over the Wi-Fi network both devices are already on.
//! It takes the same commands and gives the same events as nekodrop's AirDrop engine; its ids start with "q:".
mod link;
mod nearby;
mod wire;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use link::{id, random, Event, Link, Stop, Wish, ACCEPT, STOP};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use wire::*;

const CHUNK: usize = 512 * 1024;
const ANSWER: Duration = Duration::from_secs(120);
const MAX_GUESTS: usize = 8;

pub type Emit = Arc<dyn Fn(Value) + Send + Sync>;
type Wishes = Arc<Mutex<HashMap<String, Wish>>>;

/// What a device says about itself: version and kind, 16 bytes only Google can read, then the name.
fn info(name: &str) -> Vec<u8> {
    let mut b = vec![3 << 1]; // a visible laptop
    b.extend(random::<16>());
    b.push(name.len() as u8);
    b.extend(name.as_bytes());
    b
}

/// None when the device hides its name.
fn name(info: &[u8]) -> Option<String> {
    let text = info.get(18..18 + *info.get(17)? as usize)?;
    let name: String = String::from_utf8_lossy(text).chars().filter(|c| !c.is_control()).take(64).collect();
    (info[0] & 0x10 == 0 && !name.trim().is_empty()).then_some(name)
}

/// A name from outside, made safe for a Windows folder.
fn safe(name: &str) -> String {
    let name = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String =
        name.chars().map(|c| if c.is_control() || r#"<>:"|?*"#.contains(c) { '_' } else { c }).collect();
    let clean = clean.trim_end_matches(['.', ' ']).trim_start();
    let stem = clean.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let port = stem.strip_prefix("COM").or(stem.strip_prefix("LPT")).is_some_and(|n| n.chars().count() == 1);
    let reserved = port || matches!(stem.as_str(), "" | "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$");
    let clean = if reserved { format!("_{clean}") } else { clean.into() };
    // Cut in the middle, so the type survives.
    let all: Vec<char> = clean.chars().collect();
    if all.len() > 150 { all[..120].iter().chain(&all[all.len() - 30..]).collect() } else { clean }
}

/// Never replaces a file that is already there.
fn create(dir: &Path, name: &str) -> std::io::Result<(File, PathBuf)> {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    for n in 0..10_000 {
        let path = dir.join(if n == 0 { name.to_owned() } else { format!("{stem} ({n}){ext}") });
        match File::create_new(&path) {
            Ok(f) => return Ok((f, path)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

/// Tells the window how far a transfer is, about ten times a second.
struct Progress {
    done: u64,
    total: u64,
    at: Instant,
}

impl Progress {
    fn new(total: u64) -> Self {
        Progress { done: 0, total, at: Instant::now() }
    }
    fn add(&mut self, n: usize) -> bool {
        self.done += n as u64;
        let due = self.at.elapsed() > Duration::from_millis(100) || self.done == self.total;
        if due {
            self.at = Instant::now();
        }
        due
    }
}

struct Incoming {
    name: String,
    size: i64,
    got: i64,
    file: Option<File>,
    path: PathBuf,
}

fn announced(i: Introduction) -> Result<HashMap<i64, Incoming>, Stop> {
    let files = i.files.into_iter().map(|f| (f.payload, f.name.unwrap_or_default(), f.size));
    let texts = i.texts.into_iter().map(|t| (t.payload, "Shared text.txt".into(), t.size));
    let apps = i.apps.into_iter().flat_map(|a| {
        a.payloads.into_iter().zip(a.names).zip(a.sizes).map(|((p, n), s)| (Some(p), n, Some(s)))
    });
    let mut all = HashMap::new();
    for (payload, name, size) in files.chain(texts).chain(apps) {
        let (Some(payload), Some(size @ 0..)) = (payload, size) else { return Err("bad file list".into()) };
        all.insert(payload, Incoming { name: safe(&name), size, got: 0, file: None, path: PathBuf::new() });
    }
    Ok(all)
}

fn respond(link: &mut Link, status: i32) -> Result<(), Stop> {
    link.share(ShareV1 { kind: Some(2), response: Some(Consent { status: Some(status) }), ..Default::default() })
}

fn receive(stream: TcpStream, dir: &Path, key: &str, wish: &Wish, emit: &Emit) -> Result<(), Stop> {
    let (mut link, about) = Link::accept(stream, wish.clone())?;
    let sender = name(&about).unwrap_or_else(|| "Android device".into());
    link.pair()?;
    let list = link.expect(1, Duration::from_secs(30))?.introduction.unwrap_or_default();
    let mut files = announced(list)?;
    if files.is_empty() {
        let _ = respond(&mut link, 4); // for example a Wi-Fi password
        link.finish(Duration::from_secs(3));
        return Ok(());
    }
    let total = files.values().try_fold(0i64, |sum, f| sum.checked_add(f.size)).ok_or("bad file list")? as u64;
    let names: Vec<_> = files.values().map(|f| json!({"name": f.name})).collect();
    emit(json!({"event": "asked", "id": key, "sender": sender, "files": names, "total": total, "code": link.code}));
    let end = Instant::now() + ANSWER;
    while wish.load(Relaxed) != ACCEPT {
        let waited = link.next(Duration::from_millis(200));
        if waited.is_err() || Instant::now() > end {
            emit(json!({"event": "answered", "id": key, "how": "gone"}));
            if matches!(waited, Ok(_) | Err(Stop::Cancelled)) {
                let _ = respond(&mut link, 2);
                link.finish(Duration::from_secs(3));
            }
            return Ok(());
        }
    }
    link.files = files.keys().copied().collect();
    let mut done = vec![];
    let result = respond(&mut link, 1)
        .and_then(|_| store(&mut link, dir, &mut files, &mut done, total, &|d| {
            emit(json!({"event": "incoming", "id": key, "done": d, "total": total}))
        }));
    match result {
        Ok(()) => {
            emit(json!({"event": "stored", "id": key, "folder": dir, "names": done}));
            link.finish(Duration::from_secs(3));
        }
        Err(why) => {
            for path in files.into_values().map(|f| f.path).chain(done.iter().map(|n| dir.join(n))) {
                if !path.as_os_str().is_empty() {
                    let _ = std::fs::remove_file(path); // created by this transfer, and incomplete
                }
            }
            link.finish(Duration::from_secs(1));
            emit(json!({"event": "lost", "id": key, "reason": format!("{why:?}")}));
        }
    }
    Ok(())
}

fn store(
    link: &mut Link,
    dir: &Path,
    files: &mut HashMap<i64, Incoming>,
    done: &mut Vec<String>,
    total: u64,
    tell: &dyn Fn(u64),
) -> Result<(), Stop> {
    let mut progress = Progress::new(total);
    while !files.is_empty() {
        let Some(event) = link.next(Duration::from_secs(60))? else { return Err("the phone stopped sending".into()) };
        let Event::Part { id, offset, body, last } = event else { continue };
        let f = files.get_mut(&id).ok_or("a file came twice")?;
        if offset != f.got || body.len() as i64 > f.size - f.got {
            return Err("more data than announced".into());
        }
        if f.file.is_none() {
            let (file, path) = create(dir, &f.name)?;
            (f.file, f.path) = (Some(file), path);
        }
        if let Some(file) = &mut f.file {
            file.write_all(&body)?;
        }
        f.got += body.len() as i64;
        if progress.add(body.len()) {
            tell(progress.done);
        }
        if last {
            if f.got != f.size {
                return Err("a file came incomplete".into());
            }
            let f = files.remove(&id).unwrap();
            done.push(f.path.file_name().unwrap_or_default().to_string_lossy().into());
        }
    }
    Ok(())
}

fn send(
    stream: TcpStream,
    endpoint: &str,
    me: &str,
    files: &[PathBuf],
    wish: &Wish,
    tell: &dyn Fn(Value),
) -> Result<(), Stop> {
    let mut open = vec![];
    let mut list = vec![];
    for path in files {
        let file = File::open(path)?;
        let size = file.metadata()?.len() as i64;
        let mime = crate::sys::mime(path);
        let kind = match mime.split('/').next() {
            Some("image") => 1,
            Some("video") => 2,
            Some("audio") => 4,
            _ if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("apk")) => 3,
            _ => 0,
        };
        let (payload, name) = (id(), path.file_name().unwrap_or_default().to_string_lossy().into());
        list.push(FileInfo {
            name: Some(name),
            kind: Some(kind),
            payload: Some(payload),
            size: Some(size),
            mime: Some(mime),
            id: Some(payload),
        });
        open.push((file, payload, size));
    }
    let total = open.iter().map(|f| f.2 as u64).sum();
    let mut link = Link::connect(stream, endpoint, me, info(me), wish.clone())?;
    let result = (|| {
        link.pair()?;
        let introduction = Introduction { files: list, ..Default::default() };
        link.share(ShareV1 { kind: Some(1), introduction: Some(introduction), ..Default::default() })?;
        tell(json!({"state": "asking", "total": total, "code": link.code}));
        match link.expect(2, ANSWER)?.response.and_then(|r| r.status) {
            Some(1) => {}
            Some(3) => return Err("the phone is out of space".into()),
            Some(4) => return Err("the phone can't take this kind of file".into()),
            _ => return Err(Stop::Declined),
        }
        let mut progress = Progress::new(total);
        for (file, payload, size) in open {
            let (mut file, mut at) = (file.take(size as u64), 0);
            while at < size {
                let mut body = vec![];
                file.by_ref().take(CHUNK as u64).read_to_end(&mut body)?;
                if body.is_empty() {
                    return Err("the file changed while it was being sent".into());
                }
                let n = body.len();
                link.part(payload, 2, size, at, Some(body), false)?;
                at += n as i64;
                if progress.add(n) {
                    tell(json!({"state": "sending", "done": progress.done, "total": total}));
                }
                while link.next(Duration::ZERO)?.is_some() {} // cancelled, here or there?
            }
            link.part(payload, 2, size, size, None, true)?;
        }
        Ok(())
    })();
    if result == Err(Stop::Cancelled) {
        let _ = link.share(ShareV1 { kind: Some(6), ..Default::default() });
    }
    link.finish(Duration::from_secs(if result.is_ok() { 15 } else { 1 }));
    result
}

pub struct Quick {
    endpoint: String,
    wishes: Wishes,
    over: Arc<AtomicBool>,
    port: u16,
    emit: Emit,
}

const ME: &str = "RustDrop";

impl Quick {
    /// Becomes visible to phones on this network and starts listing them.
    pub fn start(dir: PathBuf, emit: Emit) -> std::io::Result<Self> {
        let endpoint: String = random::<4>().iter().map(|b| char::from(b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789"[*b as usize % 32])).collect();
        let v4 = TcpListener::bind(("0.0.0.0", 0))?;
        let port = v4.local_addr()?.port();
        let quick = Quick { endpoint, wishes: Default::default(), over: Default::default(), port, emit };
        // Without IPv6 on this PC the second one fails, and phones use IPv4.
        for listener in [Some(v4), TcpListener::bind(("::", port)).ok()].into_iter().flatten() {
            quick.listen(listener, dir.clone());
        }
        let mut id = vec![0x23];
        id.extend(quick.endpoint.as_bytes());
        id.extend([0xFC, 0x9F, 0x5E, 0, 0]);
        let started = nearby::start(&URL_SAFE_NO_PAD.encode(id), &URL_SAFE_NO_PAD.encode(info(ME)), port, quick.emit.clone());
        if let Err(e) = started {
            quick.stop();
            return Err(e);
        }
        Ok(quick)
    }

    fn listen(&self, listener: TcpListener, dir: PathBuf) {
        static GUEST: AtomicU32 = AtomicU32::new(0);
        let (wishes, over, emit) = (self.wishes.clone(), self.over.clone(), self.emit.clone());
        thread::spawn(move || {
            for stream in listener.incoming() {
                if over.load(Relaxed) {
                    return;
                }
                let Ok(stream) = stream else {
                    thread::sleep(Duration::from_millis(200));
                    continue;
                };
                let key = format!("q:in{}", GUEST.fetch_add(1, Relaxed));
                let wish = Wish::default();
                {
                    let mut all = wishes.lock().unwrap();
                    if all.len() >= MAX_GUESTS {
                        continue;
                    }
                    all.insert(key.clone(), wish.clone());
                }
                let (wishes, dir, emit) = (wishes.clone(), dir.clone(), emit.clone());
                thread::spawn(move || {
                    // Before the question there is nothing to tell: the phone shows its own error.
                    let _ = receive(stream, &dir, &key, &wish, &emit);
                    wishes.lock().unwrap().remove(&key);
                });
            }
        });
    }

    pub fn command(&self, c: &Value) {
        let id = c["id"].as_str().unwrap_or_default();
        let wish = |to| {
            if let Some(w) = self.wishes.lock().unwrap().get(id) {
                w.store(to, Relaxed);
            }
        };
        match c["do"].as_str().unwrap_or_default() {
            "look" => nearby::beacon(c["on"] == true),
            "answer" => wish(if c["accept"] == true { ACCEPT } else { STOP }),
            "cancel" => wish(STOP),
            "send" => self.send(id.into(), c["peer"].as_str().unwrap_or_default().into(), &c["files"]),
            _ => {}
        }
    }

    fn send(&self, key: String, peer: String, files: &Value) {
        let files: Vec<PathBuf> = serde_json::from_value(files.clone()).unwrap_or_default();
        let wish = Wish::default();
        self.wishes.lock().unwrap().insert(key.clone(), wish.clone());
        let (wishes, emit, endpoint) = (self.wishes.clone(), self.emit.clone(), self.endpoint.clone());
        thread::spawn(move || {
            let tell = |mut v: Value| {
                v["event"] = "send".into();
                v["id"] = key.as_str().into();
                emit(v);
            };
            let stream = nearby::address(&peer)
                .ok_or(Stop::from("the phone left"))
                .and_then(|a| TcpStream::connect_timeout(&a, Duration::from_secs(6)).map_err(|_| {
                    nearby::forget(&peer);
                    "the phone can't be reached on this network".into()
                }));
            let result = stream.and_then(|s| send(s, &endpoint, ME, &files, &wish, &tell));
            tell(match result {
                Ok(()) => json!({"state": "sent"}),
                Err(Stop::Declined) => json!({"state": "declined"}),
                Err(Stop::Cancelled) => json!({"state": "cancelled"}),
                Err(Stop::Failed(why)) => json!({"state": "failed", "reason": why}),
            });
            wishes.lock().unwrap().remove(&key);
        });
    }

    pub fn stop(self) {
        nearby::stop();
        self.over.store(true, Relaxed);
        for w in self.wishes.lock().unwrap().values() {
            w.store(STOP, Relaxed);
        }
        // Wakes both listeners so they can leave.
        for ip in ["127.0.0.1", "::1"] {
            let _ = TcpStream::connect((ip, self.port));
        }
        // Running transfers delete what is incomplete before RustDrop may close.
        for _ in 0..30 {
            if self.wishes.lock().unwrap().is_empty() {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests;
