#![windows_subsystem = "windows"]
// RUSTFLAGS replaces .cargo/config.toml, and then RustDrop only starts on PCs with Visual C++ installed.
#[cfg(not(any(debug_assertions, target_feature = "crt-static")))]
compile_error!("add -C target-feature=+crt-static to RUSTFLAGS");

mod core;
mod look;
mod paint;
mod quick;
mod setup;
mod sys;
mod ui;

use crate::core::{Action, Core, Msg, Phase, View};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, PostThreadMessageW, TranslateMessage, MSG, WM_APP,
};

/// What the worker, the tray and the main thread share.
#[derive(Default)]
struct Shared {
    view: Mutex<View>,
    show: AtomicBool,
    exit: AtomicBool,
    window: Mutex<Option<Window>>,
    thread: u32,
}

/// The process that draws. It ends when its pipe closes, so it never outlives this one.
struct Window {
    id: u32,
    pipe: ChildStdin,
    sent: String,
    end: JoinHandle<()>,
}

impl Window {
    fn show(&mut self, view: &Mutex<View>) {
        let Ok(line) = serde_json::to_string(&*view.lock().unwrap()) else { return };
        if line != self.sent {
            let _ = writeln!(self.pipe, "{line}");
            self.sent = line;
        }
    }
}

impl Shared {
    fn wake(&self) {
        if let Some(w) = &mut *self.window.lock().unwrap() {
            w.show(&self.view);
        }
        let _ = unsafe { PostThreadMessageW(self.thread, WM_APP, WPARAM(0), LPARAM(0)) };
    }

    fn open(self: &Arc<Self>, tx: Sender<Msg>) -> std::io::Result<()> {
        let mut window = self.window.lock().unwrap();
        if let Some(w) = &mut *window {
            return writeln!(w.pipe);
        }
        let mut child = Command::new(std::env::current_exe()?)
            .arg("--window")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let (id, said, shared) = (child.id(), child.stdout.take().unwrap(), self.clone());
        let pipe = child.stdin.take().unwrap();
        let end = std::thread::spawn(move || {
            for line in BufReader::new(said).lines().map_while(Result::ok) {
                if let Ok(msg) = serde_json::from_str(&line) {
                    let _ = tx.send(msg);
                }
            }
            let _ = child.wait();
            shared.window.lock().unwrap().take_if(|w| w.id == id);
        });
        window.insert(Window { id, pipe, sent: String::new(), end }).show(&self.view);
        Ok(())
    }
}

struct Tray {
    icon: TrayIcon,
    said: &'static str,
}

impl Tray {
    fn new(tx: Sender<Msg>, shared: Arc<Shared>) -> Result<Self, Box<dyn std::error::Error>> {
        let menu = Menu::new();
        let (open, quit) = (MenuItem::new("Open RustDrop", true, None), MenuItem::new("Quit", true, None));
        menu.append_items(&[&open, &quit])?;
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_icon(Icon::from_resource(2, None)?)
            .build()?;
        let clicked = shared.clone();
        TrayIconEvent::set_event_handler(Some(move |e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                if clicked.window.lock().unwrap().take().is_none() {
                    clicked.show.store(true, Relaxed);
                    clicked.wake();
                }
            }
        }));
        let open = open.id().clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
            if e.id == open {
                shared.show.store(true, Relaxed);
                shared.wake();
            } else {
                let _ = tx.send(Msg::Quit);
            }
        })));
        Ok(Tray { icon, said: "" })
    }

    fn update(&mut self, shared: &Shared) {
        let (said, off) = {
            let v = shared.view.lock().unwrap();
            let said = match (v.android, v.phase) {
                (false, Phase::Off) => "Off",
                (true, Phase::Off) => "Android on",
                (false, _) => "iPhone on",
                (true, _) => "Android and iPhone on",
            };
            (said, said == "Off")
        };
        if said != self.said {
            self.said = said;
            let _ = self.icon.set_tooltip(Some(format!("RustDrop: {said}")));
            let _ = self.icon.set_icon(Icon::from_resource(if off { 2 } else { 1 }, None).ok());
        }
    }
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let installed = std::env::current_exe().is_ok_and(|me| me == sys::home());
    let result = match args.first().and_then(|a| a.to_str()) {
        Some("--install") => sys::install().map(drop),
        Some("--uninstall") => uninstall(),
        Some("--window") => ui::window(),
        _ if !installed => setup::run(),
        _ => app(args.iter().filter_map(|a| std::path::absolute(a).ok()).collect()),
    };
    if let Err(e) = result {
        rfd::MessageDialog::new().set_title("RustDrop").set_description(e.to_string()).show();
    }
}

fn uninstall() -> Result<(), Box<dyn std::error::Error>> {
    let sure = rfd::MessageDialog::new()
        .set_title("RustDrop")
        .set_description("Remove RustDrop from this PC? Files you received stay in Downloads.")
        .set_buttons(rfd::MessageButtons::YesNo)
        .show();
    if sure == rfd::MessageDialogResult::Yes { sys::uninstall() } else { Ok(()) }
}

/// Lives in the tray, without anything that only a window needs.
fn app(files: Vec<PathBuf>) -> Result<(), Box<dyn std::error::Error>> {
    if sys::hand_over(&files) {
        return Ok(());
    }
    let (tx, rx) = channel();
    sys::listen(tx.clone())?;
    if !files.is_empty() {
        let _ = tx.send(Msg::Add(files));
    }
    let shared =
        Arc::new(Shared { show: true.into(), thread: unsafe { GetCurrentThreadId() }, ..Default::default() });
    let mut tray = Tray::new(tx.clone(), shared.clone())?;
    let (worker_tx, worker_shared) = (tx.clone(), shared.clone());
    std::thread::spawn(move || work(worker_tx, rx, worker_shared));
    while !shared.exit.load(Relaxed) {
        tray.update(&shared);
        if shared.show.swap(false, Relaxed) {
            shared.open(tx.clone())?;
        }
        let mut message = MSG::default();
        unsafe {
            if !GetMessageW(&mut message, None, 0, 0).as_bool() {
                break;
            }
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    let window = shared.window.lock().unwrap().take();
    if let Some(w) = window {
        drop(w.pipe);
        let _ = w.end.join(); // an installer may be waiting to replace the program file
    }
    Ok(())
}

/// Runs the decisions in `core` on real hardware.
fn work(tx: Sender<Msg>, rx: Receiver<Msg>, shared: Arc<Shared>) {
    sys::com();
    sys::watch_radio(tx.clone());
    let mut core = Core::new(Instant::now());
    let mut engine: Option<sys::Engine> = None;
    let mut quick: Option<quick::Quick> = None;
    let mut run = 0u32;
    let current = Arc::new(Mutex::new(run));
    loop {
        // Off waits for a message; on only needs a clock.
        let beat = match core.view.phase {
            Phase::Off => Duration::MAX,
            Phase::On => Duration::from_secs(3),
            _ => Duration::from_secs(1),
        };
        let msg = match rx.recv_timeout(beat) {
            Ok(m) => m,
            Err(RecvTimeoutError::Timeout) => Msg::Tick(sys::online()),
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let actions = core.handle(msg, Instant::now());
        for action in actions {
            let result = match action {
                Action::Radio(c) => sys::radio(&c),
                Action::Engine(c) => engine.as_mut().map_or(Ok(()), |e| e.send(&c)),
                Action::StartEngine => {
                    run += 1;
                    *current.lock().unwrap() = run;
                    let (tx, current, mine) = (tx.clone(), current.clone(), run);
                    let started = sys::Engine::start(&["--name", "RustDrop"], &sys::downloads(), move |e| {
                        // An engine that was told to stop has nothing more to say.
                        if *current.lock().unwrap() == mine {
                            let _ = tx.send(e.map_or(Msg::EngineDied, Msg::Engine));
                        }
                    });
                    started.map(|e| engine = Some(e))
                }
                Action::Quick(c) => {
                    quick.iter().for_each(|q| q.command(&c));
                    Ok(())
                }
                Action::StartQuick => {
                    let tx = Mutex::new(tx.clone());
                    let emit = Arc::new(move |e| drop(tx.lock().unwrap().send(Msg::Engine(e))));
                    match quick::Quick::start(sys::downloads(), emit) {
                        Ok(q) => quick = Some(q),
                        Err(e) => core.quick_failed(&e.to_string()),
                    }
                    Ok(())
                }
                Action::StopQuick => {
                    quick.take().into_iter().for_each(quick::Quick::stop);
                    Ok(())
                }
                Action::StopEngine => {
                    *current.lock().unwrap() = 0;
                    engine.take().into_iter().for_each(sys::Engine::stop);
                    Ok(())
                }
                Action::Mark(files) => {
                    // Disks without NTFS cannot hold the mark; the file itself is fine.
                    files.iter().for_each(|f| drop(sys::mark(f)));
                    Ok(())
                }
                Action::Notify { title, body, open } => {
                    let _ = sys::notify(&title, &body, &open);
                    Ok(())
                }
                Action::Show => {
                    shared.show.store(true, Relaxed);
                    Ok(())
                }
                Action::Exit => {
                    shared.exit.store(true, Relaxed);
                    Ok(())
                }
            };
            if let Err(e) = result {
                core.view.note = format!("nekodrop isn't responding: {e}");
                let _ = tx.send(Msg::Off);
            }
        }
        *shared.view.lock().unwrap() = core.view.clone();
        shared.wake();
    }
}
