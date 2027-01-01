use crate::core::{Msg, Phase, View};
use crate::{sys, Shared};
use eframe::egui::{self, vec2, Align, Color32, Layout, RichText, Sense, ViewportCommand as Cmd};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

const RUST: Color32 = Color32::from_rgb(206, 66, 43);
const SIZE: egui::Vec2 = vec2(360.0, 500.0);

struct App {
    tx: Sender<Msg>,
    shared: Arc<Shared>,
    tray: TrayIcon,
    /// Where the tray icon was clicked, in physical pixels.
    clicked: Arc<Mutex<Option<(f64, f64)>>>,
    visible: bool,
    lit: bool,
}

pub fn run(tx: Sender<Msg>, rx: Receiver<Msg>, shared: Arc<Shared>) -> eframe::Result {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/on.png")).expect("bundled icon");
    let viewport = egui::ViewportBuilder::default()
        .with_inner_size(SIZE)
        .with_resizable(false)
        .with_maximize_button(false)
        .with_icon(icon);
    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    eframe::run_native(
        "RustDrop",
        options,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            ctx.all_styles_mut(|s| {
                for (style, font) in &mut s.text_styles {
                    font.size = if *style == egui::TextStyle::Small { 12.0 } else { 15.0 };
                }
                s.spacing.item_spacing = vec2(8.0, 8.0);
            });
            let (worker_tx, worker_shared, worker_ctx) = (tx.clone(), shared.clone(), ctx.clone());
            std::thread::spawn(move || crate::work(worker_tx, rx, worker_shared, || worker_ctx.request_repaint()));

            let quit = MenuItem::new("Ieșire", true, None);
            let menu = Menu::new();
            menu.append(&quit)?;
            let tray = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .with_tooltip("RustDrop: oprit")
                .with_icon(Icon::from_resource(2, None)?)
                .build()?;
            let clicked = Arc::new(Mutex::new(None));
            let (on_click, click_ctx) = (clicked.clone(), ctx.clone());
            TrayIconEvent::set_event_handler(Some(move |e| {
                if let TrayIconEvent::Click {
                    rect, button: MouseButton::Left, button_state: MouseButtonState::Up, ..
                } = e
                {
                    *on_click.lock().unwrap() = Some((rect.position.x + f64::from(rect.size.width), rect.position.y));
                    click_ctx.request_repaint();
                }
            }));
            let quit_tx = tx.clone();
            MenuEvent::set_event_handler(Some(Arc::new(move |_| drop(quit_tx.send(Msg::Quit)))));
            Ok(Box::new(App { tx, shared, tray, clicked, visible: true, lit: false }))
        }),
    )
}

fn size(bytes: u64) -> String {
    match bytes {
        0..1_000_000 => format!("{} KB", bytes.div_ceil(1000)),
        1_000_000..1_000_000_000 => format!("{:.1} MB", bytes as f64 / 1e6),
        _ => format!("{:.2} GB", bytes as f64 / 1e9),
    }
}

fn count(n: usize) -> String {
    match n {
        1 => "1 fișier".into(),
        2..20 => format!("{n} fișiere"),
        _ => format!("{n} de fișiere"),
    }
}

fn toggle(ui: &mut egui::Ui, on: bool, enabled: bool) -> bool {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(64.0, 34.0), sense);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, on, "RustDrop"));
    let t = ui.ctx().animate_bool(response.id, on);
    let track = if on { RUST } else { ui.visuals().widgets.inactive.bg_fill };
    ui.painter().rect_filled(rect, 17.0, if enabled { track } else { track.gamma_multiply(0.5) });
    let x = egui::lerp(rect.left() + 17.0..=rect.right() - 17.0, t);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), 13.0, Color32::WHITE);
    if response.has_focus() {
        ui.painter().rect_stroke(rect.expand(3.0), 20.0, (2.0, RUST), egui::StrokeKind::Outside);
    }
    response.clicked()
}

fn status(v: &View) -> &'static str {
    match v.phase {
        Phase::Off => "Oprit",
        Phase::Starting => "Pornește… internetul se întrerupe câteva secunde",
        Phase::Joining => "Reconectez Wi-Fi-ul…",
        Phase::On if v.shared => "Pornit, internetul rămâne",
        Phase::On => "Pornit, fără internet până la final",
        Phase::Stopping => "Se oprește… revine Wi-Fi-ul",
    }
}

fn wide(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>, fill: Option<Color32>) -> bool {
    ui.vertical_centered_justified(|ui| {
        let mut b = egui::Button::new(text).min_size(vec2(0.0, 40.0)).corner_radius(8.0);
        if let Some(c) = fill {
            b = b.fill(c);
        }
        ui.add(b).clicked()
    })
    .inner
}

impl App {
    fn say(&self, msg: Msg) {
        let _ = self.tx.send(msg);
    }

    fn pick(&self) {
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            if let Some(files) = rfd::FileDialog::new().set_title("Alege fișierele").pick_files() {
                let _ = tx.send(Msg::Add(files));
            }
        });
    }

    fn body(&self, ui: &mut egui::Ui, v: &View) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("RustDrop").size(24.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let on = !matches!(v.phase, Phase::Off | Phase::Stopping);
                if toggle(ui, on, v.phase != Phase::Stopping) {
                    self.say(if on { Msg::Off } else { Msg::On(sys::wifi()) });
                }
            });
        });
        ui.label(status(v));
        if !v.note.is_empty() {
            ui.label(&v.note);
        }
        ui.add_space(8.0);

        if let Some(a) = v.asks.first() {
            ui.group(|ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(format!("{} vrea să-ți trimită", a.sender)).strong());
                ui.label(format!("{}, {}", count(a.files.len()), size(a.total)));
                for f in a.files.iter().take(3) {
                    ui.add(egui::Label::new(f).truncate());
                }
                if wide(ui, RichText::new("Acceptă").color(Color32::WHITE), Some(RUST)) {
                    self.say(Msg::Answer(true));
                }
                if wide(ui, "Refuză", None) {
                    self.say(Msg::Answer(false));
                }
            });
            return;
        }
        if let Some((done, total)) = v.incoming {
            ui.label("Se primește…");
            ui.add(egui::ProgressBar::new(done as f32 / total.max(1) as f32).text(size(done)).fill(RUST));
        }
        if let Some(j) = &v.job {
            ui.label(match j.state.as_str() {
                "asking" => format!("Aștept ca {} să accepte…", j.to),
                _ => format!("Se trimite către {}…", j.to),
            });
            ui.add(egui::ProgressBar::new(j.done as f32 / j.total.max(1) as f32).text(size(j.done)).fill(RUST));
            if wide(ui, "Anulează", None) {
                self.say(Msg::Cancel);
            }
            return;
        }
        if !v.received.is_empty() {
            for name in v.received.iter().take(3) {
                ui.add(egui::Label::new(name).truncate());
            }
            if wide(ui, "Deschide Downloads", None) {
                let _ = std::process::Command::new("explorer").arg(sys::downloads()).spawn();
            }
            ui.add_space(8.0);
        }

        if v.files.is_empty() {
            if wide(ui, "Alege fișiere sau trage-le aici", None) {
                self.pick();
            }
        } else {
            ui.horizontal(|ui| {
                ui.label(RichText::new(count(v.files.len())).strong());
                if ui.button("Adaugă").clicked() {
                    self.pick();
                }
                if ui.button("Golește").clicked() {
                    self.say(Msg::Clear);
                }
            });
            egui::ScrollArea::vertical().max_height(110.0).show(ui, |ui| {
                for f in &v.files {
                    let name = f.file_name().unwrap_or_default().to_string_lossy();
                    ui.add(egui::Label::new(name).truncate());
                }
            });
        }
        ui.add_space(8.0);
        if v.phase != Phase::On {
            return;
        }
        if v.peers.is_empty() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Caut dispozitive…");
            });
            ui.label("Pe iPhone: deblocat, AirDrop pe Everyone for 10 Minutes.");
        } else if v.files.is_empty() {
            ui.label("Văzute în apropiere:");
            for (_, name) in &v.peers {
                ui.label(RichText::new(name).strong());
            }
        } else {
            ui.label("Trimite către:");
            for (id, name) in &v.peers {
                if wide(ui, RichText::new(name).color(Color32::WHITE), Some(RUST)) {
                    self.say(Msg::Send(id.clone()));
                }
            }
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if self.shared.exit.load(Relaxed) {
            return ctx.send_viewport_cmd(Cmd::Close);
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(Cmd::CancelClose);
            ctx.send_viewport_cmd(Cmd::Visible(false));
            self.visible = false;
        }
        let mut show = self.shared.show.swap(false, Relaxed);
        if let Some((right, top)) = self.clicked.lock().unwrap().take() {
            if self.visible && !ctx.input(|i| i.viewport().minimized.unwrap_or(false)) {
                ctx.send_viewport_cmd(Cmd::Visible(false));
                self.visible = false;
            } else {
                show = true;
                let scale = ctx.pixels_per_point();
                let at = egui::pos2(right as f32 / scale - SIZE.x, top as f32 / scale - SIZE.y - 48.0);
                ctx.send_viewport_cmd(Cmd::OuterPosition(at.max(egui::pos2(0.0, 0.0))));
            }
        }
        if show {
            ctx.send_viewport_cmd(Cmd::Visible(true));
            ctx.send_viewport_cmd(Cmd::Minimized(false));
            ctx.send_viewport_cmd(Cmd::Focus);
            self.visible = true;
        }
        let v = self.shared.view.lock().unwrap();
        let _ = self.tray.set_tooltip(Some(format!("RustDrop: {}", status(&v))));
        let lit = v.phase != Phase::Off;
        if lit != self.lit {
            self.lit = lit;
            let _ = self.tray.set_icon(Icon::from_resource(if lit { 1 } else { 2 }, None).ok());
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let dropped: Vec<std::path::PathBuf> = ui.input(|i| i.raw.dropped_files.iter().map(|f| f.path().into()).collect());
        if !dropped.is_empty() {
            self.say(Msg::Add(dropped));
        }
        let v = self.shared.view.lock().unwrap().clone();
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(ui.style()).inner_margin(20.0))
            .show(ui, |ui| self.body(ui, &v));
    }
}
