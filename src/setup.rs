//! The installer: three short lessons, then one click.
use crate::look::*;
use crate::paint::{open, Screen};
use crate::sys;
use egui::{self, pos2, vec2, Align2, Color32, Rect, Sense, Stroke, Ui, ViewportCommand as Cmd};
use std::sync::mpsc::{channel, Receiver};

const PAGES: [(&str, &str); 6] = [
    ("Welcome to RustDrop", "Share with iPhone and Android.\nSend photos and files from your PC, and get them back."),
    (
        "Send from anywhere",
        "Right-click a file, then choose Send to and RustDrop.\nAndroid phones show up by themselves.\nFor an iPhone, turn on its switch first.",
    ),
    (
        "Receive with a yes",
        "Click the icon by the clock and turn on your phone's switch.\nOn the phone, tap Share, Quick Share or AirDrop, RustDrop.\nNothing is saved until you accept.",
    ),
    (
        "Two ways to share",
        "Android uses the Wi-Fi you're already on. Internet stays on.\nAirDrop needs the Wi-Fi card for itself, so internet can\npause while you share with an iPhone.",
    ),
    ("Ready to install", ""),
    (
        "You're all set",
        "Find RustDrop by the clock. If Windows asks about networks,\nallow both kinds, or Android phones can't send to this PC.",
    ),
];
const INSTALL: usize = 4;
const DONE: usize = 5;

struct Setup {
    icon: egui::TextureHandle,
    page: usize,
    work: Option<Receiver<Result<(), String>>>,
    error: String,
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    open("RustDrop Setup", vec2(560.0, 440.0), false, |ctx| {
        let mut png = png::Decoder::new(std::io::Cursor::new(include_bytes!("../assets/on.png"))).read_info().unwrap();
        let mut rgba = vec![0; png.output_buffer_size().unwrap()];
        let info = png.next_frame(&mut rgba).expect("bundled icon");
        let image = egui::ColorImage::from_rgba_unmultiplied([info.width as usize, info.height as usize], &rgba);
        let icon = ctx.load_texture("icon", image, Default::default());
        Box::new(Setup { icon, page: 0, work: None, error: String::new() })
    })
}

fn window(ui: &Ui, rect: Rect) {
    let l = look(ui);
    ui.painter().rect(rect, 12.0, l.card, Stroke::new(1.0, l.line), egui::StrokeKind::Inside);
}

fn phone(ui: &Ui, center: egui::Pos2, screen: Color32) {
    let body = Rect::from_center_size(center, vec2(62.0, 118.0));
    ui.painter().rect_filled(body, 14.0, look(ui).text);
    ui.painter().rect_filled(body.shrink(4.0), 11.0, screen);
    let island = Rect::from_center_size(body.center_top() + vec2(0.0, 12.0), vec2(20.0, 6.0));
    ui.painter().rect_filled(island, 3.0, look(ui).text);
}

fn picture(ui: &Ui, page: usize, area: Rect, icon: &egui::TextureHandle) {
    let (l, p, c) = (look(ui), ui.painter(), area.center());
    let text = |at, s: &str, font, color| p.text(at, Align2::LEFT_CENTER, s, font, color);
    match page {
        1 => {
            let menu = Rect::from_min_size(c + vec2(-190.0, -66.0), vec2(150.0, 126.0));
            window(ui, menu);
            for (i, s) in ["Open", "Send to", "Copy", "Delete"].iter().enumerate() {
                let at = menu.left_top() + vec2(16.0, 21.0 + i as f32 * 28.0);
                if i == 1 {
                    let row = Rect::from_center_size(pos2(menu.center().x, at.y), vec2(138.0, 26.0));
                    p.rect_filled(row, 7.0, BLUE);
                }
                text(at, s, plain(14.0), if i == 1 { Color32::WHITE } else { l.text });
            }
            let side = Rect::from_min_size(c + vec2(-32.0, -42.0), vec2(124.0, 38.0));
            window(ui, side);
            text(side.left_center() + vec2(16.0, 0.0), "RustDrop", bold(14.0), l.text);
            phone(ui, c + vec2(160.0, 0.0), BLUE);
        }
        2 => {
            phone(ui, c + vec2(-165.0, 0.0), BLUE);
            let ask = Rect::from_center_size(c + vec2(50.0, 0.0), vec2(250.0, 122.0));
            window(ui, ask);
            text(ask.left_top() + vec2(18.0, 26.0), "iPhone", bold(15.0), l.text);
            text(ask.left_top() + vec2(18.0, 48.0), "would like to share a photo", plain(13.0), l.dim);
            for (x, s, fill, ink) in [(18.0, "Decline", l.line, l.text), (129.0, "Accept", BLUE, Color32::WHITE)] {
                let b = Rect::from_min_size(ask.left_top() + vec2(x, 74.0), vec2(103.0, 32.0));
                p.rect_filled(b, 9.0, fill);
                p.text(b.center(), Align2::CENTER_CENTER, s, bold(13.0), ink);
            }
        }
        3 => {
            for (x, s, color) in [(-95.0, "Android", GREEN), (95.0, "iPhone", BLUE)] {
                let at = c + vec2(x, -10.0);
                rings(ui, at, 62.0, color);
                p.circle_filled(at, 9.0, color);
                p.text(at + vec2(0.0, 80.0), Align2::CENTER_CENTER, s, bold(14.0), l.text);
            }
        }
        _ => {
            rings(ui, c, 84.0, l.line);
            let all = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            p.image(icon.id(), Rect::from_center_size(c, vec2(92.0, 92.0)), all, Color32::WHITE);
            if page == DONE {
                let at = c + vec2(38.0, 38.0);
                p.circle_filled(at, 17.0, GREEN);
                let tick = vec![at + vec2(-7.0, 0.0), at + vec2(-2.0, 5.0), at + vec2(7.0, -5.0)];
                p.add(egui::Shape::line(tick, Stroke::new(3.0, Color32::WHITE)));
            }
        }
    }
}

impl Setup {
    fn install(&mut self, ctx: &egui::Context) {
        self.error.clear();
        let (tx, rx) = channel();
        self.work = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(sys::install().map(drop).map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
    }

    fn details(&self, ui: &mut Ui) {
        let l = look(ui);
        ui.vertical_centered(|ui| {
            if !self.error.is_empty() {
                ui.label(egui::RichText::new(&self.error).color(l.text));
            } else if sys::nekodrop_ready() {
                line(ui, "nekodrop is installed. RustDrop goes in your own Programs folder.", plain(15.0), l.dim);
            } else {
                line(ui, "Android works right away. For iPhone, also get nekodrop, a free driver.", plain(15.0), l.dim);
                ui.add_space(6.0);
                if button(ui, "Get nekodrop", vec2(140.0, 34.0), false) {
                    sys::open("https://github.com/zheznanohana/nekodrop/releases".as_ref());
                }
            }
        });
    }
}

impl Screen for Setup {
    fn ui(&mut self, ui: &mut Ui) {
        if let Some(result) = self.work.as_ref().and_then(|w| w.try_recv().ok()) {
            self.work = None;
            match result {
                Ok(()) => self.page = DONE,
                Err(e) => self.error = format!("Couldn't install: {e}"),
            }
        }
        let frame = egui::Frame::central_panel(ui.style()).inner_margin(24.0);
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            draggable(ui, 48.0);
            let l = look(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                ui.set_height(26.0);
                if self.work.is_none() && close(ui) {
                    ui.ctx().send_viewport_cmd(Cmd::Close);
                }
            });
            let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 184.0), Sense::hover());
            picture(ui, self.page, area, &self.icon);
            ui.add_space(8.0);
            let (title, body) = PAGES[self.page];
            ui.vertical_centered(|ui| {
                line(ui, title, bold(26.0), l.text);
                if !body.is_empty() {
                    ui.label(egui::RichText::new(body).font(plain(15.0)).color(l.dim));
                }
            });
            if self.page == INSTALL {
                self.details(ui);
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                let row = egui::Layout::left_to_right(egui::Align::Center);
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 36.0), row, |ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(110.0, 36.0), Sense::hover());
                    for i in 0..PAGES.len() {
                        let at = rect.left_center() + vec2(5.0 + i as f32 * 14.0, 0.0);
                        ui.painter().circle_filled(at, 3.5, if i == self.page { BLUE } else { l.line });
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.work.is_some() {
                            ui.add(egui::Spinner::new().size(22.0).color(BLUE));
                            return;
                        }
                        let next = match self.page {
                            INSTALL => "Install",
                            DONE => "Open RustDrop",
                            _ => "Continue",
                        };
                        if button(ui, next, vec2(if self.page == DONE { 140.0 } else { 104.0 }, 36.0), true) {
                            match self.page {
                                INSTALL => self.install(ui.ctx()),
                                DONE => {
                                    sys::open(&sys::home());
                                    ui.ctx().send_viewport_cmd(Cmd::Close);
                                }
                                _ => self.page += 1,
                            }
                        }
                        if (1..DONE).contains(&self.page) && button(ui, "Back", vec2(76.0, 36.0), false) {
                            self.page -= 1;
                        }
                    });
                });
            });
        });
    }
}
