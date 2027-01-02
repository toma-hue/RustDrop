//! Windows and nekodrop: pipes, the engine process, Wi-Fi name, shortcuts.
use crate::core::{Msg, Wifi};
use serde_json::{json, Value};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::io::FromRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::Sender;
use std::time::Duration;
use std::{io, thread};
use windows::core::{w, Interface, HSTRING, PWSTR};
use windows::Data::Xml::Dom::XmlDocument;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::WiFi::*;
use windows::Win32::Networking::NetworkListManager::{INetworkListManager, NetworkListManager};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND};
use windows::Win32::System::Com::*;
use windows::Win32::System::Pipes::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const SERVICE: &str = r"\\.\pipe\nekodrop";
const OWN: &str = if cfg!(test) { r"\\.\pipe\RustDrop-test" } else { r"\\.\pipe\RustDrop" };
pub const ENGINE: &str = r"C:\Program Files\nekodrop\nekodrop-engine.exe";
const NO_WINDOW: u32 = 0x0800_0000;

fn open_pipe(path: &str) -> io::Result<File> {
    let mut last = None;
    for _ in 0..20 {
        // The server is briefly without a free instance after each connection.
        match OpenOptions::new().read(path == SERVICE).write(true).open(path) {
            Ok(f) => return Ok(f),
            Err(e) if e.kind() == io::ErrorKind::NotFound && path == OWN => return Err(e),
            Err(e) => last = Some(e),
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err(last.unwrap())
}

/// Own handle per command: a write on the event handle would wait behind its blocked read.
pub fn radio(command: &Value) -> io::Result<()> {
    let mut f = open_pipe(SERVICE)?;
    writeln!(f, "{command}")?;
    f.sync_all()?; // returns once the service has read it
    thread::sleep(Duration::from_millis(50)); // it drops what it has read but not handled when we leave
    Ok(())
}

pub fn watch_radio(tx: Sender<Msg>) {
    thread::spawn(move || loop {
        if let Ok(f) = File::open(SERVICE) {
            for line in BufReader::new(f).lines().map_while(Result::ok) {
                match serde_json::from_str::<Value>(&line) {
                    Ok(v) if v["event"] == "state" => {
                        if tx.send(Msg::Radio(v)).is_err() {
                            return;
                        }
                    }
                    _ => {}
                }
            }
        }
        let _ = tx.send(Msg::Radio(Value::Null));
        thread::sleep(Duration::from_secs(3));
    });
}

pub struct Engine {
    child: Child,
    stdin: ChildStdin,
}

impl Engine {
    pub fn start(extra: &[&str], out: &Path, event: impl Fn(Option<Value>) + Send + 'static) -> io::Result<Self> {
        let mut child = Command::new(ENGINE)
            .args(["airdrop", "--outdir"])
            .arg(out)
            .args(extra)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(NO_WINDOW)
            .spawn()?;
        let stdout = child.stdout.take().unwrap();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str(&line) {
                    event(Some(v));
                }
            }
            event(None);
        });
        Ok(Engine { stdin: child.stdin.take().unwrap(), child })
    }

    pub fn send(&mut self, command: &Value) -> io::Result<()> {
        writeln!(self.stdin, "{command}")
    }

    /// Lets it say goodbye to the phone; killed only if it hangs.
    pub fn stop(mut self) {
        let _ = self.send(&json!({"do": "quit"}));
        for _ in 0..50 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
        let _ = self.child.kill();
    }
}

pub fn wifi() -> Wifi {
    unsafe {
        let (mut version, mut h) = (0, HANDLE::default());
        if WlanOpenHandle(2, None, &mut version, &mut h) != 0 {
            return Wifi::None; // no Wi-Fi service, so no Wi-Fi to lose
        }
        let mut found = Wifi::None;
        let mut list = std::ptr::null_mut();
        if WlanEnumInterfaces(h, None, &mut list) == 0 {
            let all = std::slice::from_raw_parts((*list).InterfaceInfo.as_ptr(), (*list).dwNumberOfItems as usize);
            for i in all.iter().filter(|i| i.isState == wlan_interface_state_connected) {
                let (mut size, mut data) = (0, std::ptr::null_mut());
                let op = wlan_intf_opcode_current_connection;
                found = Wifi::Hidden;
                if WlanQueryInterface(h, &i.InterfaceGuid, op, None, &mut size, &mut data, None) == 0 {
                    let s = (*(data as *const WLAN_CONNECTION_ATTRIBUTES)).wlanAssociationAttributes.dot11Ssid;
                    if let Ok(name) = std::str::from_utf8(&s.ucSSID[..s.uSSIDLength.min(32) as usize]) {
                        found = Wifi::Name(name.into());
                    }
                    WlanFreeMemory(data);
                }
            }
            WlanFreeMemory(list as _);
        }
        WlanCloseHandle(h, None);
        found
    }
}

/// Call on a thread that has called `com()`.
pub fn online() -> bool {
    unsafe {
        CoCreateInstance::<_, INetworkListManager>(&NetworkListManager, None, CLSCTX_ALL)
            .and_then(|m| m.IsConnectedToInternet())
            .is_ok_and(|b| b.as_bool())
    }
}

pub fn com() {
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
}

fn folder(id: &windows::core::GUID) -> PathBuf {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).expect("a Windows user folder");
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as _));
        s.into()
    }
}

pub fn downloads() -> PathBuf {
    folder(&FOLDERID_Downloads)
}

fn tell(message: Value) -> bool {
    open_pipe(OWN).and_then(|mut f| f.write_all(message.to_string().as_bytes())).is_ok()
}

/// Hands the files to a RustDrop that is already running. False when there is none.
pub fn hand_over(files: &[PathBuf]) -> bool {
    tell(json!(files))
}

/// Closes a running RustDrop, which first gives the Wi-Fi card back.
fn quit_running() -> io::Result<()> {
    if !tell(json!("quit")) {
        return Ok(());
    }
    for _ in 0..120 {
        thread::sleep(Duration::from_millis(500));
        if matches!(std::fs::metadata(OWN), Err(e) if e.kind() == io::ErrorKind::NotFound) {
            thread::sleep(Duration::from_millis(500)); // the file is unlocked just after the pipe goes
            return Ok(());
        }
    }
    Err(io::Error::other("RustDrop is still running. Quit it from its tray icon and try again."))
}

/// Receives files from later "Send to" clicks. Only this Windows user can write to the pipe.
pub fn listen(tx: Sender<Msg>) -> windows::core::Result<()> {
    fn pipe(first: bool) -> windows::core::Result<HANDLE> {
        let access = if first { PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE } else { PIPE_ACCESS_INBOUND };
        let h = unsafe {
            let mode = PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
            CreateNamedPipeW(&HSTRING::from(OWN), access, mode, PIPE_UNLIMITED_INSTANCES, 0, 65536, 0, None)
        };
        if h.is_invalid() { Err(windows::core::Error::from_thread()) } else { Ok(h) }
    }
    let mut next = pipe(true)?.0 as usize;
    thread::spawn(move || loop {
        let h = HANDLE(next as _);
        let _ = unsafe { ConnectNamedPipe(h, None) }; // an early client is an error here, and fine
        let ahead = pipe(false);
        let mut text = String::new();
        let mut f = unsafe { File::from_raw_handle(h.0) };
        let _ = f.read_to_string(&mut text);
        if let Ok(files) = serde_json::from_str::<Vec<PathBuf>>(&text) {
            let _ = tx.send(Msg::Add(files));
        } else if text == "\"quit\"" {
            let _ = tx.send(Msg::Quit);
        }
        match ahead {
            Ok(h) => next = h.0 as usize,
            Err(_) => return,
        }
    });
    Ok(())
}

fn shortcuts() -> [PathBuf; 2] {
    [folder(&FOLDERID_SendTo).join("RustDrop.lnk"), folder(&FOLDERID_Programs).join("RustDrop.lnk")]
}

pub fn home() -> PathBuf {
    folder(&FOLDERID_UserProgramFiles).join("RustDrop").join("rustdrop.exe")
}

pub fn nekodrop_ready() -> bool {
    Path::new(ENGINE).exists()
}

fn set(key: &str, name: &str, value: &str) -> windows::core::Result<()> {
    let text = HSTRING::from(value);
    unsafe {
        let (key, name) = (HSTRING::from(key), HSTRING::from(name));
        RegSetKeyValueW(HKEY_CURRENT_USER, &key, &name, REG_SZ.0, Some(text.as_ptr() as _), text.len() as u32 * 2 + 2).ok()
    }
}

const NOTIFIER: &str = r"Software\Classes\AppUserModelId\RustDrop";
const LISTED: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\RustDrop";

/// A plain copy would keep the download mark, and Windows could block the installed program again at every start.
fn place(from: &Path, to: &Path) -> io::Result<()> {
    let new = to.with_extension("new");
    std::fs::write(&new, std::fs::read(from)?)?;
    std::fs::rename(new, to)
}

/// Copies the program to the user's own Programs folder and adds "Send to", Start menu and Settings entries.
pub fn install() -> Result<PathBuf, Box<dyn std::error::Error>> {
    com();
    let exe = home();
    std::fs::create_dir_all(exe.parent().unwrap())?;
    let me = std::env::current_exe()?;
    if me != exe {
        quit_running()?;
        place(&me, &exe)?;
    }
    let icon = exe.with_file_name("rustdrop.png");
    std::fs::write(&icon, include_bytes!("../assets/on.png"))?;
    for link in shortcuts() {
        unsafe {
            let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            l.SetPath(&HSTRING::from(exe.as_path()))?;
            l.SetDescription(w!("Send with AirDrop"))?;
            l.cast::<IPersistFile>()?.Save(&HSTRING::from(link.as_path()), true)?;
        }
    }
    let path = exe.display().to_string();
    set(NOTIFIER, "DisplayName", "RustDrop")?;
    set(NOTIFIER, "IconUri", &icon.display().to_string())?;
    set(LISTED, "DisplayName", "RustDrop")?;
    set(LISTED, "DisplayVersion", env!("CARGO_PKG_VERSION"))?;
    set(LISTED, "DisplayIcon", &path)?;
    set(LISTED, "Publisher", "RustDrop")?;
    set(LISTED, "UninstallString", &format!("\"{path}\" --uninstall"))?;
    Ok(exe)
}

/// Removes everything `install` added. Received files and nekodrop stay.
pub fn uninstall() -> Result<(), Box<dyn std::error::Error>> {
    quit_running()?;
    for link in shortcuts() {
        if link.exists() {
            std::fs::remove_file(link)?;
        }
    }
    for key in [NOTIFIER, LISTED] {
        let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key)) };
    }
    let exe = home();
    let _ = std::fs::remove_file(exe.with_file_name("rustdrop.png"));
    // A running program cannot delete itself. rmdir only takes an empty folder.
    let (file, dir) = (exe.display(), exe.parent().unwrap().display());
    Command::new("cmd")
        .raw_arg(format!("/d /c ping -n 3 127.0.0.1 >nul & del \"{file}\" & rmdir \"{dir}\""))
        .current_dir(std::env::temp_dir())
        .creation_flags(NO_WINDOW)
        .spawn()?;
    Ok(())
}

/// Marks received files as coming from outside, as a browser does, so Windows and Office open them with care.
pub fn mark(file: &Path) -> io::Result<()> {
    let mut stream = file.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n")
}

/// What Windows calls this type of file, so a phone puts photos with its photos.
pub fn mime(file: &Path) -> String {
    let ext = HSTRING::from(format!(".{}", file.extension().unwrap_or_default().to_string_lossy()));
    let mut text = [0u16; 128];
    let mut len = text.len() as u32;
    let found = unsafe {
        AssocQueryStringW(ASSOCF_NONE, ASSOCSTR_CONTENTTYPE, &ext, None, Some(PWSTR(text.as_mut_ptr())), &mut len)
    };
    if found.is_ok() && len > 1 {
        String::from_utf16_lossy(&text[..len as usize - 1])
    } else {
        "application/octet-stream".into()
    }
}

/// A file, a folder, a program or a web page, as a double-click would.
pub fn open(what: &Path) {
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(what), None, None, SW_SHOWNORMAL) };
}

fn url(path: &Path) -> String {
    let mut buffer = [0u16; 2084];
    let mut len = buffer.len() as u32;
    let made = unsafe { UrlCreateFromPathW(&HSTRING::from(path), PWSTR(buffer.as_mut_ptr()), &mut len, 0) };
    if made.is_ok() { String::from_utf16_lossy(&buffer[..len as usize]) } else { String::new() }
}

/// File and device names come from other people: they must stay text inside the notification's XML.
fn xml(text: &str) -> String {
    let clean: String = text.chars().filter(|c| !c.is_control()).collect();
    clean.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn toast(title: &str, body: &str, open: &Path) -> String {
    let link = xml(&url(open));
    let picture = open.extension().is_some_and(|e| ["jpg", "jpeg", "png"].iter().any(|p| e.eq_ignore_ascii_case(p)));
    let image = if picture { format!("<image placement=\"appLogoOverride\" src=\"{link}\"/>") } else { String::new() };
    let (title, body) = (xml(title), xml(body));
    format!(
        "<toast activationType=\"protocol\" launch=\"{link}\"><visual><binding template=\"ToastGeneric\">\
         <text>{title}</text><text>{body}</text>{image}</binding></visual></toast>"
    )
}

/// Windows itself opens the file on a click, even after RustDrop has quit.
pub fn notify(title: &str, body: &str, open: &Path) -> windows::core::Result<()> {
    let doc = XmlDocument::new()?;
    doc.LoadXml(&HSTRING::from(toast(title, body, open)))?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from("RustDrop"))?
        .Show(&ToastNotification::CreateToastNotification(&doc)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{channel, Receiver};
    use std::time::Instant;

    fn wait(rx: &Receiver<Value>, want: &[(&str, &str)]) -> Value {
        let end = Instant::now() + Duration::from_secs(20);
        let mut seen = vec![];
        while let Ok(v) = rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            if want.iter().all(|(k, w)| v[k] == *w) {
                return v;
            }
            seen.push(v);
        }
        panic!("no {want:?} in {seen:?}");
    }

    /// Two real engines over ::1: no radio, and the internet stays up.
    fn transfer(accept: bool, ports: [&str; 2]) {
        let dir = std::env::temp_dir().join(format!("rustdrop-test-{}-{accept}", std::process::id()));
        let (out, src) = (dir.join("out"), dir.join("poză test.bin"));
        std::fs::create_dir_all(&out).unwrap();
        let bytes: Vec<u8> = (0..3_000_000u32).map(|i| (i.wrapping_mul(2654435761) >> 24) as u8).collect();
        std::fs::write(&src, &bytes).unwrap();
        let engine = |args: &[&str]| {
            let (tx, rx) = channel();
            let e = Engine::start(args, &out, move |v| drop(v.map(|v| tx.send(v)))).unwrap();
            (e, rx)
        };
        let (mut r, from_r) = engine(&["--loopback", "--port", ports[0], "--name", "Receiver"]);
        let peer = format!("[::1]:{}", ports[0]);
        let (mut s, from_s) = engine(&["--loopback", "--port", ports[1], "--peer", &peer, "--name", "Sender"]);
        wait(&from_r, &[("event", "receiving")]);
        wait(&from_s, &[("event", "ready")]);
        s.send(&json!({"do": "look", "on": true})).unwrap();
        let id = wait(&from_s, &[("event", "peer"), ("name", "Receiver")])["id"].clone();
        s.send(&json!({"do": "send", "id": "t", "peer": id, "files": [src]})).unwrap();
        let ask = wait(&from_r, &[("event", "asked"), ("sender", "Sender")]);
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0, "stored before the user agreed");
        r.send(&json!({"do": "answer", "id": ask["id"], "accept": accept})).unwrap();
        wait(&from_s, &[("event", "send"), ("state", if accept { "sent" } else { "declined" })]);
        if accept {
            let name = wait(&from_r, &[("event", "stored")])["names"][0].as_str().unwrap().to_owned();
            assert!(std::fs::read(out.join(name)).unwrap() == bytes, "file changed on the way");
        } else {
            assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0);
        }
        s.stop();
        r.stop();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore = "needs nekodrop installed"]
    fn accepted_file_arrives_intact() {
        transfer(true, ["18991", "18995"]);
    }

    #[test]
    #[ignore = "needs nekodrop installed"]
    fn declined_file_is_not_stored() {
        transfer(false, ["18981", "18985"]);
    }

    #[test]
    fn a_second_start_hands_its_files_over() {
        let (tx, rx) = channel();
        assert!(!hand_over(&["x".into()]));
        listen(tx.clone()).unwrap();
        assert!(listen(tx).is_err(), "only one RustDrop may own the pipe");
        for name in ["a b.txt", "poză.jpg"] {
            assert!(hand_over(&[name.into()]));
            let Ok(Msg::Add(files)) = rx.recv_timeout(Duration::from_secs(5)) else { panic!("nothing arrived") };
            assert_eq!(files, [PathBuf::from(name)]);
        }
    }

    #[test]
    fn hostile_names_stay_text_in_a_notification() {
        let evil = "a\"/><action x='1'>&\u{7}.jpg";
        let doc = XmlDocument::new().unwrap();
        doc.LoadXml(&HSTRING::from(toast(evil, evil, &Path::new(r"C:\d").join("poză & #1%.jpg")))).unwrap();
        assert_eq!(doc.GetElementsByTagName(&"action".into()).unwrap().Length().unwrap(), 0);
        let text = doc.GetElementsByTagName(&"text".into()).unwrap().Item(0).unwrap().InnerText().unwrap();
        assert_eq!(text, evil.replace('\u{7}', ""));
        let link = doc.DocumentElement().unwrap().GetAttribute(&"launch".into()).unwrap().to_string_lossy();
        assert!(link.starts_with("file:///C:/d/") && link.contains("%23") && link.contains("%25"), "{link}");
    }

    #[test]
    fn marking_keeps_the_file() {
        let f = std::env::temp_dir().join(format!("rustdrop-mark-{}.txt", std::process::id()));
        std::fs::write(&f, "x").unwrap();
        mark(&f).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "x");
        assert!(std::fs::read_to_string(format!("{}:Zone.Identifier", f.display())).unwrap().contains("ZoneId=3"));
        std::fs::remove_file(f).unwrap();
    }

    #[test]
    fn installing_drops_the_download_mark() {
        let dir = std::env::temp_dir();
        let [from, to] = ["a", "b"].map(|n| dir.join(format!("rustdrop-place-{n}-{}.exe", std::process::id())));
        for (f, text) in [(&from, "new"), (&to, "old")] {
            std::fs::write(f, text).unwrap();
            mark(f).unwrap();
        }
        place(&from, &to).unwrap();
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "new");
        assert!(std::fs::metadata(format!("{}:Zone.Identifier", to.display())).is_err());
        [from, to].iter().for_each(|f| std::fs::remove_file(f).unwrap());
    }
}
