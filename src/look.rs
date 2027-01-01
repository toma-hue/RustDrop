//! The shared look of both windows: system font, quiet surfaces, one blue accent.
use eframe::egui::{self, vec2, Align2, Color32, FontFamily, FontId, Pos2, Sense, Stroke, StrokeKind, Ui, Vec2};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETWORKAREA};

pub const BLUE: Color32 = Color32::from_rgb(0, 113, 227);
pub const GREEN: Color32 = Color32::from_rgb(52, 199, 89);

pub struct Look {
    pub card: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub line: Color32,
    pub knob: Color32,
}

pub fn look(ui: &Ui) -> Look {
    if ui.visuals().dark_mode {
        Look {
            card: Color32::from_rgb(44, 44, 46),
            text: Color32::from_rgb(245, 245, 247),
            dim: Color32::from_rgb(161, 161, 166),
            line: Color32::from_rgb(72, 72, 76),
            knob: Color32::from_rgb(99, 99, 104),
        }
    } else {
        Look {
            card: Color32::WHITE,
            text: Color32::from_rgb(29, 29, 31),
            dim: Color32::from_rgb(98, 98, 103),
            line: Color32::from_rgb(214, 214, 219),
            knob: Color32::from_rgb(174, 174, 180),
        }
    }
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

pub fn plain(size: f32) -> FontId {
    FontId::proportional(size)
}

fn style(ctx: &egui::Context) -> std::io::Result<()> {
    let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let mut fonts = egui::FontDefinitions::empty();
    for (name, file) in [("text", "segoeui.ttf"), ("bold", "seguisb.ttf")] {
        let data = std::fs::read(format!(r"{windows}\Fonts\{file}"))?;
        fonts.font_data.insert(name.into(), egui::FontData::from_owned(data).into());
    }
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        fonts.families.insert(family, vec!["text".into()]);
    }
    fonts.families.insert(FontFamily::Name("bold".into()), vec!["bold".into(), "text".into()]);
    ctx.set_fonts(fonts);
    ctx.all_styles_mut(|s| {
        s.text_styles.values_mut().for_each(|f| *f = plain(14.0));
        s.spacing.item_spacing = vec2(8.0, 6.0);
        s.interaction.selectable_labels = false;
        s.visuals.panel_fill =
            if s.visuals.dark_mode { Color32::from_rgb(28, 28, 30) } else { Color32::from_rgb(245, 245, 247) };
    });
    Ok(())
}

/// Opens a borderless rounded window and returns once it is closed. Nothing of it stays in memory after that.
pub fn open<A: eframe::App + 'static>(
    title: &str,
    size: Vec2,
    by_the_tray: bool,
    make: impl FnOnce(&egui::Context) -> A + 'static,
) -> eframe::Result {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/on.png")).expect("bundled icon");
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size(size)
        .with_resizable(false)
        .with_decorations(false)
        .with_icon(icon)
        .with_visible(true);
    if by_the_tray {
        let mut area = RECT::default();
        let scale = unsafe {
            let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&raw mut area as _), Default::default());
            GetDpiForSystem() as f32 / 96.0
        };
        let corner = egui::pos2(area.right as f32 / scale, area.bottom as f32 / scale);
        viewport = viewport.with_position(corner - size - vec2(12.0, 12.0)).with_taskbar(false).with_always_on_top();
    }
    let options =
        eframe::NativeOptions { viewport, centered: !by_the_tray, run_and_return: true, ..Default::default() };
    eframe::run_native(
        title,
        options,
        Box::new(move |cc| {
            style(&cc.egui_ctx)?;
            if let Ok(RawWindowHandle::Win32(h)) = cc.window_handle().map(|h| h.as_raw()) {
                let round = DWMWCP_ROUND;
                let _ = unsafe {
                    DwmSetWindowAttribute(
                        HWND(h.hwnd.get() as _),
                        DWMWA_WINDOW_CORNER_PREFERENCE,
                        &raw const round as _,
                        size_of_val(&round) as u32,
                    )
                };
            }
            Ok(Box::new(make(&cc.egui_ctx)))
        }),
    )
}

/// The empty top of a borderless window moves it.
pub fn draggable(ui: &Ui, height: f32) {
    let bar = egui::Rect::from_min_size(ui.ctx().content_rect().min, vec2(ui.ctx().content_rect().width(), height));
    if ui.interact(bar, ui.scope_id().with("bar"), Sense::drag()).drag_started() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
}

fn focus(ui: &Ui, r: &egui::Response, radius: f32) {
    if r.has_focus() {
        ui.painter().rect_stroke(r.rect.expand(2.0), radius + 2.0, (2.0, BLUE), StrokeKind::Outside);
    }
}

pub fn close(ui: &mut Ui) -> bool {
    let l = look(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Close"));
    ui.painter().circle_filled(rect.center(), 13.0, if r.hovered() { l.line } else { l.card });
    for d in [vec2(4.0, 4.0), vec2(4.0, -4.0)] {
        ui.painter().line_segment([rect.center() - d, rect.center() + d], Stroke::new(1.6, l.dim));
    }
    focus(ui, &r, 13.0);
    r.clicked()
}

pub fn toggle(ui: &mut Ui, label: &str, on: bool, enabled: bool) -> bool {
    let (rect, r) = ui.allocate_exact_size(vec2(48.0, 28.0), if enabled { Sense::click() } else { Sense::hover() });
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, on, label));
    switch(ui, rect, ui.ctx().animate_bool(r.id, on), enabled);
    focus(ui, &r, 14.0);
    r.clicked()
}

pub fn switch(ui: &Ui, rect: egui::Rect, t: f32, enabled: bool) {
    let track = look(ui).knob.lerp_to_gamma(GREEN, t).gamma_multiply(if enabled { 1.0 } else { 0.5 });
    let half = rect.height() / 2.0;
    ui.painter().rect_filled(rect, half, track);
    let x = egui::lerp(rect.left() + half..=rect.right() - half, t);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), half - 2.5, Color32::WHITE);
}

pub fn button(ui: &mut Ui, text: &str, size: Vec2, main: bool) -> bool {
    let l = look(ui);
    let (rect, r) = ui.allocate_exact_size(size, Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
    let (fill, ink) = if main { (BLUE, Color32::WHITE) } else { (l.line, l.text) };
    let fill = if r.hovered() { fill.lerp_to_gamma(l.text, 0.12) } else { fill };
    ui.painter().rect_filled(rect, 10.0, fill);
    ui.painter().text(rect.center() - vec2(0.0, 1.0), Align2::CENTER_CENTER, text, bold(14.0), ink);
    focus(ui, &r, 10.0);
    r.clicked()
}

pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(look(ui).card)
        .corner_radius(14.0)
        .inner_margin(14.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

pub fn line(ui: &mut Ui, text: &str, font: FontId, color: Color32) {
    ui.add(egui::Label::new(egui::RichText::new(text).font(font).color(color)).truncate());
}

pub fn rings(ui: &Ui, center: Pos2, size: f32, color: Color32) {
    for i in 1..=4 {
        let c = color.gamma_multiply(1.1 - i as f32 * 0.25);
        ui.painter().circle_stroke(center, size * i as f32 / 4.0, Stroke::new(1.5, c));
    }
}

/// One slow wave, drawn 20 times a second and only while something is being looked for.
pub fn wave(ui: &Ui, center: Pos2, size: f32) {
    let t = (ui.input(|i| i.time) / 2.2).fract() as f32;
    ui.painter().circle_stroke(center, size * t, Stroke::new(2.0, BLUE.gamma_multiply(1.0 - t)));
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
}

pub fn avatar(ui: &Ui, center: Pos2, radius: f32, name: &str, android: bool) {
    ui.painter().circle_filled(center, radius, Color32::from_rgb(142, 142, 147));
    let small = name.to_lowercase();
    let device = if small.contains("iphone") || android && !small.contains("tab") {
        Some(vec2(0.62, 1.1))
    } else if small.contains("ipad") || android {
        Some(vec2(0.86, 1.1))
    } else {
        None
    };
    if let Some(shape) = device {
        let body = egui::Rect::from_center_size(center, shape * radius);
        ui.painter().rect_stroke(body, radius * 0.16, Stroke::new(2.5, Color32::WHITE), StrokeKind::Inside);
        if android {
            ui.painter().circle_filled(body.center_top() + vec2(0.0, 7.0), 1.8, Color32::WHITE);
            return;
        }
        let bar = center + vec2(0.0, body.height() / 2.0 - 6.5);
        ui.painter().line_segment([bar - vec2(4.0, 0.0), bar + vec2(4.0, 0.0)], Stroke::new(1.5, Color32::WHITE));
        return;
    }
    let initial = name.chars().next().unwrap_or('?').to_uppercase().to_string();
    ui.painter().text(center, Align2::CENTER_CENTER, initial, bold(radius * 0.85), Color32::WHITE);
}

pub fn arc(ui: &Ui, center: Pos2, radius: f32, part: f32) {
    let turn = std::f32::consts::TAU * part.clamp(0.0, 1.0);
    let n = 48;
    let at = |i: i32| center + radius * Vec2::angled(turn * i as f32 / n as f32 - std::f32::consts::FRAC_PI_2);
    ui.painter().add(egui::Shape::line((0..=n).map(at).collect(), Stroke::new(3.5, BLUE)));
}
