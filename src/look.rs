//! The shared look of both windows: system font, quiet surfaces, one blue accent.
use egui::{self, vec2, Align2, Color32, FontFamily, FontId, Pos2, Sense, Stroke, StrokeKind, Ui, Vec2};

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

pub fn style(ctx: &egui::Context) -> std::io::Result<()> {
    let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let mut fonts = egui::FontDefinitions::empty();
    for (name, file) in [("text", "segoeui.ttf"), ("bold", "seguisb.ttf")] {
        // Mapped, so the copy Windows already holds serves here too. Windows never changes these files while they are open.
        let file = std::fs::File::open(format!(r"{windows}\Fonts\{file}"))?;
        let data = Box::leak(Box::new(unsafe { memmap2::Mmap::map(&file)? }));
        fonts.font_data.insert(name.into(), egui::FontData::from_static(data).into());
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
