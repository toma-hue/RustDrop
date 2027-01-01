#![windows_subsystem = "windows"]
mod core;
mod sys;
mod ui;

use crate::core::{Action, Core, Msg, Phase, View};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What the worker and the window share.
#[derive(Default)]
pub struct Shared {
    pub view: Mutex<View>,
    pub show: AtomicBool,
    pub exit: AtomicBool,
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let say = |text: String| {
        rfd::MessageDialog::new().set_title("RustDrop").set_description(text).show();
    };
    match args.first().and_then(|a| a.to_str()) {
        Some("--install") => {
            return match sys::install() {
                Ok(exe) => drop(std::process::Command::new(exe).spawn()),
                Err(e) => say(format!("Instalarea nu a mers: {e}")),
            }
        }
        Some("--uninstall") => {
            return match sys::uninstall() {
                Ok(()) => {}
                Err(e) => say(format!("Dezinstalarea nu a mers: {e}")),
            }
        }
        _ => {}
    }
    let files: Vec<PathBuf> = args.iter().filter_map(|a| std::path::absolute(a).ok()).collect();
    if sys::hand_over(&files) {
        return;
    }
    let (tx, rx) = channel();
    if let Err(e) = sys::listen(tx.clone()) {
        return say(format!("RustDrop nu a putut porni: {e}"));
    }
    if !files.is_empty() {
        let _ = tx.send(Msg::Add(files));
    }
    let shared = Arc::new(Shared::default());
    if let Err(e) = ui::run(tx, rx, shared) {
        say(format!("Fereastra nu a putut porni: {e}"));
    }
}

/// Runs the decisions in `core` on real hardware.
pub fn work(tx: Sender<Msg>, rx: Receiver<Msg>, shared: Arc<Shared>, repaint: impl Fn()) {
    sys::com();
    sys::watch_radio(tx.clone());
    let mut core = Core::new(Instant::now());
    let mut engine: Option<sys::Engine> = None;
    let mut run = 0u32;
    let current = Arc::new(Mutex::new(run));
    loop {
        let msg = match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(m) => m,
            Err(RecvTimeoutError::Timeout) if core.view.phase == Phase::Off => continue,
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
                core.view.note = format!("nekodrop nu răspunde: {e}");
                let _ = tx.send(Msg::Off);
            }
        }
        *shared.view.lock().unwrap() = core.view.clone();
        repaint();
    }
}
