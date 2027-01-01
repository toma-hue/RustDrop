#![windows_subsystem = "windows"]
mod core;
mod look;
mod setup;
mod sys;
mod ui;

use crate::core::{Action, Core, Msg, Phase, View};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, PostThreadMessageW, TranslateMessage, MSG, WM_APP,
};

/// What the worker, the tray and the window share.
#[derive(Default)]
pub struct Shared {
    view: Mutex<View>,
    show: AtomicBool,
    close: AtomicBool,
    exit: AtomicBool,
    /// Set while the window exists.
    window: Mutex<Option<eframe::egui::Context>>,
    thread: u32,
}

impl Shared {
    fn wake(&self) {
        if let Some(w) = &*self.window.lock().unwrap() {
            w.request_repaint();
        }
        let _ = unsafe { PostThreadMessageW(self.thread, WM_APP, WPARAM(0), LPARAM(0)) };
    }
}

pub struct Tray {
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
                let open = clicked.window.lock().unwrap().is_some();
                if open { &clicked.close } else { &clicked.show }.store(true, Relaxed);
                clicked.wake();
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
            (ui::status(&v), v.phase == Phase::Off)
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
        _ if !installed => setup::run().map_err(Into::into),
        Some("--tray") => app(vec![], false),
        _ => app(args.iter().filter_map(|a| std::path::absolute(a).ok()).collect(), true),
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

/// Lives in the tray. The window and its graphics driver are loaded only while it is open.
fn app(files: Vec<PathBuf>, show: bool) -> Result<(), Box<dyn std::error::Error>> {
    if show && sys::hand_over(&files) {
        return Ok(());
    }
    let (tx, rx) = channel();
    if show {
        sys::listen(tx.clone())?;
    } else if !(0..50).any(|_| {
        // The process this one replaces is still leaving.
        std::thread::sleep(Duration::from_millis(100));
        sys::listen(tx.clone()).is_ok()
    }) {
        return Ok(());
    }
    if !files.is_empty() {
        let _ = tx.send(Msg::Add(files));
    }
    let shared =
        Arc::new(Shared { show: show.into(), thread: unsafe { GetCurrentThreadId() }, ..Default::default() });
    let tray = Rc::new(RefCell::new(Tray::new(tx.clone(), shared.clone())?));
    let (worker_tx, worker_shared) = (tx.clone(), shared.clone());
    std::thread::spawn(move || work(worker_tx, rx, worker_shared));
    while !shared.exit.load(Relaxed) {
        tray.borrow_mut().update(&shared);
        if shared.show.swap(false, Relaxed) {
            ui::open(ui::App { tx: tx.clone(), shared: shared.clone(), tray: tray.clone() })?;
            shared.close.store(false, Relaxed);
            let idle = {
                let v = shared.view.lock().unwrap();
                v.phase == Phase::Off && v.files.is_empty()
            };
            if idle && !shared.show.load(Relaxed) && !shared.exit.load(Relaxed) {
                // The graphics driver stays loaded until a process ends, so a fresh one does the waiting.
                std::process::Command::new(std::env::current_exe()?).arg("--tray").spawn()?;
                return Ok(());
            }
            continue;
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
    Ok(())
}

/// Runs the decisions in `core` on real hardware.
fn work(tx: Sender<Msg>, rx: Receiver<Msg>, shared: Arc<Shared>) {
    sys::com();
    sys::watch_radio(tx.clone());
    let mut core = Core::new(Instant::now());
    let mut engine: Option<sys::Engine> = None;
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
        // Files from "Send to" are a request to send now, so AirDrop starts with them.
        let start = matches!(&msg, Msg::Add(f) if !f.is_empty()) && core.view.phase == Phase::Off;
        let mut actions = core.handle(msg, Instant::now());
        if start && !core.view.files.is_empty() {
            actions.extend(core.handle(Msg::On(sys::wifi()), Instant::now()));
        }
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
