use crate::core::{android, summary, target, Msg, Phase, View};
use crate::look::*;
use crate::paint::{open, Screen};
use crate::sys;
use egui::{vec2, Align, Layout, Sense, TextFormat, Ui, ViewportCommand as Cmd};
use std::io::Write;
use std::sync::{Arc, Mutex};

struct App {
    view: Arc<Mutex<View>>,
}

/// The window is a process of its own, so closing it frees all it used while transfers go on.
/// It reads what to show from stdin, one `View` per line, and writes what the user does to stdout.
pub fn window() -> Result<(), Box<dyn std::error::Error>> {
    let mut first = String::new();
    if std::io::stdin().read_line(&mut first)? == 0 {
        return Ok(());
    }
    let view = Arc::new(Mutex::new(serde_json::from_str(&first)?));
    open("RustDrop", vec2(360.0, 600.0), true, move |ctx| {
        let (ctx, seen) = (ctx.clone(), view.clone());
        std::thread::spawn(move || {
            for line in std::io::stdin().lines().map_while(Result::ok) {
                match serde_json::from_str(&line) {
                    Ok(v) => *seen.lock().unwrap() = v,
                    Err(_) => ctx.send_viewport_cmd(Cmd::Focus), // an empty line: asked for again
                }
                ctx.request_repaint();
            }
            ctx.send_viewport_cmd(Cmd::Close);
            ctx.request_repaint();
        });
        Box::new(App { view })
    })
}

fn tell(msg: &Msg) {
    if let Ok(line) = serde_json::to_string(msg) {
        let _ = writeln!(std::io::stdout(), "{line}");
    }
}

fn size(bytes: u64) -> String {
    match bytes {
        0..1_000_000 => format!("{} KB", bytes.div_ceil(1000)),
        1_000_000..1_000_000_000 => format!("{:.1} MB", bytes as f64 / 1e6),
        _ => format!("{:.2} GB", bytes as f64 / 1e9),
    }
}

fn status(v: &View) -> &'static str {
    match v.phase {
        Phase::Off => "AirDrop. Pauses internet briefly",
        Phase::Starting => "Turning on. Internet is paused",
        Phase::Joining => "Reconnecting Wi-Fi",
        Phase::On if v.shared => "On. Wi-Fi stays connected",
        Phase::On => "On. Wi-Fi returns after this transfer",
        Phase::Stopping => "Turning off",
    }
}

fn switch_row(ui: &mut Ui, name: &str, about: &str, on: bool, enabled: bool) -> bool {
    let l = look(ui);
    let size = vec2(ui.available_width(), 38.0);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        let clicked = toggle(ui, name, on, enabled);
        ui.with_layout(Layout::top_down(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            line(ui, name, bold(14.0), l.text);
            line(ui, about, plain(12.0), l.dim);
        });
        clicked
    })
    .inner
}

impl App {
    fn say(&self, msg: Msg) {
        tell(&msg);
    }

    fn pick(&self) {
        std::thread::spawn(|| {
            if let Some(files) = rfd::FileDialog::new().set_title("Choose files to send").pick_files() {
                tell(&Msg::Add(files));
            }
        });
    }

    fn header(&self, ui: &mut Ui, v: &View) {
        let l = look(ui);
        ui.horizontal(|ui| {
            line(ui, "RustDrop", bold(22.0), l.text);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if close(ui) {
                    ui.ctx().send_viewport_cmd(Cmd::Close);
                }
            });
        });
        ui.add_space(4.0);
        let on = !matches!(v.phase, Phase::Off | Phase::Stopping);
        card(ui, |ui| {
            let about = if v.android { "On. Internet stays on" } else { "Quick Share. Internet stays on" };
            if switch_row(ui, "Android", about, v.android, true) {
                self.say(Msg::Android(!v.android));
            }
            let rect = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover()).0;
            ui.painter().rect_filled(rect, 0.0, l.line);
            if switch_row(ui, "iPhone", status(v), on, v.phase != Phase::Stopping) {
                self.say(if on { Msg::Off } else { Msg::On(sys::wifi()) });
            }
        });
        if !v.note.is_empty() {
            ui.label(egui::RichText::new(&v.note).font(plain(13.0)).color(l.text));
        }
    }

    fn ask(&self, ui: &mut Ui, v: &View) {
        let (l, a) = (look(ui), &v.asks[0]);
        ui.add_space((ui.available_height() - 250.0).max(0.0) / 2.0);
        card(ui, |ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 76.0), Sense::hover());
            avatar(ui, rect.center(), 32.0, &a.sender, android(&a.id));
            ui.vertical_centered(|ui| {
                line(ui, &a.sender, bold(17.0), l.text);
                let what = match a.files.as_slice() {
                    [one] => one.clone(),
                    all => format!("{} items", all.len()),
                };
                line(ui, &format!("would like to share {what}"), plain(14.0), l.dim);
                line(ui, &size(a.total), plain(13.0), l.dim);
                if !a.code.is_empty() {
                    line(ui, &format!("Code {}. Check it on the phone", a.code), plain(13.0), l.dim);
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let half = vec2((ui.available_width() - 8.0) / 2.0, 38.0);
                if button(ui, "Decline", half, false) {
                    self.say(Msg::Answer(false));
                }
                if button(ui, "Accept", half, true) {
                    self.say(Msg::Answer(true));
                }
            });
        });
    }

    fn people(&self, ui: &mut Ui, v: &View) {
        let l = look(ui);
        let area = ui.available_rect_before_wrap();
        let (center, reach) = (area.center(), area.height().min(area.width()) / 2.0 - 4.0);
        rings(ui, center, reach, l.line);
        if v.peers.is_empty() {
            let airdrop = v.phase != Phase::Off;
            let looking = v.phase == Phase::On || v.android && !v.files.is_empty();
            let text = match (v.android || airdrop, looking) {
                (false, _) => "Turn on what your phone uses",
                (_, true) => "Looking for devices nearby",
                (_, false) if v.android => "Ready to receive",
                _ => "",
            };
            let hint = match (v.android, v.phase == Phase::On) {
                (true, true) => "On the phone, let everyone find it",
                (true, false) if looking => "On the phone, set Quick Share to Everyone",
                (true, false) => "To send, choose a file first",
                (false, true) => "On the iPhone, set AirDrop to Everyone for 10 Minutes",
                _ => "",
            };
            if looking || matches!(v.phase, Phase::Starting | Phase::Joining) {
                wave(ui, center, reach);
            }
            let painter = ui.painter();
            painter.circle_filled(center, 8.0, if v.android || v.phase == Phase::On { BLUE } else { l.knob });
            painter.text(center + vec2(0.0, 28.0), egui::Align2::CENTER_CENTER, text, bold(14.0), l.text);
            painter.text(center + vec2(0.0, 50.0), egui::Align2::CENTER_CENTER, hint, plain(12.0), l.dim);
            return;
        }
        let rows = v.peers.len().div_ceil(3) as f32;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.add_space((area.height() - rows * 112.0).max(0.0) / 2.0);
            for row in v.peers.chunks(3) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space((ui.available_width() - row.len() as f32 * 104.0) / 2.0);
                    for (id, name) in row {
                        self.person(ui, v, id, name);
                    }
                });
            }
        });
    }

    fn person(&self, ui: &mut Ui, v: &View, id: &str, name: &str) {
        let l = look(ui);
        let (rect, r) = ui.allocate_exact_size(vec2(104.0, 106.0), Sense::click());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Send to {name}")));
        let at = rect.center_top() + vec2(0.0, 42.0);
        avatar(ui, at, if r.hovered() || r.has_focus() { 34.0 } else { 32.0 }, name, android(id));
        if let Some(j) = v.job.as_ref().filter(|j| j.to == name) {
            if j.state == "asking" {
                wave(ui, at, 40.0);
            } else {
                arc(ui, at, 38.0, j.done as f32 / j.total.max(1) as f32);
            }
        }
        let format = TextFormat::simple(plain(13.0), l.text);
        let mut job = egui::text::LayoutJob::single_section(name.into(), format);
        job.wrap = egui::text::TextWrapping::truncate_at_width(100.0);
        let text = ui.painter().layout_job(job);
        ui.painter().galley(rect.center_top() + vec2(-text.size().x / 2.0, 82.0), text, l.text);
        if r.clicked() {
            if v.files.is_empty() { self.pick() } else { self.say(Msg::Send(id.into())) }
        }
    }

    fn footer(&self, ui: &mut Ui, v: &View) {
        let l = look(ui);
        if let Some((_, done, total)) = v.incoming {
            return card(ui, |ui| {
                line(ui, "Receiving", bold(14.0), l.text);
                ui.add(egui::ProgressBar::new(done as f32 / total.max(1) as f32).desired_height(6.0).fill(BLUE));
                line(ui, &format!("{} of {}", size(done), size(total)), plain(12.0), l.dim);
            });
        }
        let row = |ui: &mut Ui, top: &str, below: &str, add: &mut dyn FnMut(&mut Ui)| {
            card(ui, |ui| {
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), 38.0),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        add(ui);
                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            line(ui, top, bold(14.0), l.text);
                            line(ui, below, plain(12.0), l.dim);
                        });
                    },
                );
            });
        };
        if let Some(j) = &v.job {
            let below = match j.state.as_str() {
                "asking" if j.code.is_empty() => format!("Waiting for {}", j.to),
                "asking" => format!("Waiting. Code {}", j.code),
                _ => format!("{} of {}", size(j.done), size(j.total)),
            };
            return row(ui, &summary(&v.files), &below, &mut |ui| {
                if button(ui, "Cancel", vec2(76.0, 32.0), false) {
                    self.say(Msg::Cancel);
                }
            });
        }
        if !v.files.is_empty() {
            let below = if v.peers.is_empty() { "Ready to send" } else { "Click a device to send" };
            return row(ui, &summary(&v.files), below, &mut |ui| {
                if button(ui, "Clear", vec2(60.0, 32.0), false) {
                    self.say(Msg::Clear);
                }
                if button(ui, "Add", vec2(52.0, 32.0), false) {
                    self.pick();
                }
            });
        }
        // The layout grows upwards, so the received card ends up above this one.
        row(ui, "Drop files here", "or right-click, Send to, RustDrop", &mut |ui| {
            if button(ui, "Choose", vec2(76.0, 32.0), false) {
                self.pick();
            }
        });
        if !v.received.is_empty() {
            row(ui, &summary(&v.received), "Received in Downloads", &mut |ui| {
                if button(ui, "Open", vec2(64.0, 32.0), true) {
                    sys::open(&target(&v.received));
                }
            });
        }
    }
}

impl Screen for App {
    fn ui(&mut self, ui: &mut Ui) {
        let dropped: Vec<std::path::PathBuf> =
            ui.input(|i| i.raw.dropped_files.iter().map(|f| f.path().into()).collect());
        if !dropped.is_empty() {
            self.say(Msg::Add(dropped));
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            ui.ctx().send_viewport_cmd(Cmd::Close);
        }
        let v = self.view.lock().unwrap().clone();
        egui::CentralPanel::default().frame(egui::Frame::central_panel(ui.style()).inner_margin(18.0)).show(ui, |ui| {
            draggable(ui, 48.0);
            self.header(ui, &v);
            if !v.asks.is_empty() {
                return self.ask(ui, &v);
            }
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                self.footer(ui, &v);
                ui.add_space(6.0);
                let size = ui.available_size();
                ui.allocate_ui_with_layout(size, Layout::top_down(Align::Min), |ui| self.people(ui, &v));
            });
        });
    }
}
