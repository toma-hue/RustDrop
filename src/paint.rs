//! Opens a window and draws egui into it with the processor. A graphics driver would take 50 MB for a few flat shapes.
use crate::look;
use egui::epaint::{ClippedPrimitive, ImageDelta, Mesh, Primitive, Vertex};
use egui::{vec2, ColorImage, Context, FontInsert, TextureId, Ui, Vec2, ViewportCommand, ViewportId};
use egui_winit::winit::application::ApplicationHandler;
use egui_winit::winit::event::WindowEvent;
use egui_winit::winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use egui_winit::winit::platform::windows::IconExtWindows;
use egui_winit::winit::window::{Icon, Window, WindowId};
use egui_winit::{accesskit_winit, State};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::HashMap;
use std::error::Error;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
use windows::Win32::Graphics::Gdi::{
    GetDC, ReleaseDC, SetDIBitsToDevice, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS,
};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETWORKAREA};

/// Animations need no more than this.
const FRAME: Duration = Duration::from_millis(16);

pub trait Screen {
    fn ui(&mut self, ui: &mut Ui);
}

type Make = Box<dyn FnOnce(&Context) -> Box<dyn Screen>>;

enum Event {
    Repaint(Option<Instant>),
    Access(accesskit_winit::Event),
}

impl From<accesskit_winit::Event> for Event {
    fn from(e: accesskit_winit::Event) -> Self {
        Event::Access(e)
    }
}

/// Listing every font on the PC takes time and memory, so it waits for a letter that Segoe UI lacks.
#[derive(Default)]
struct Fallback(OnceLock<egui_system_font_provider::SystemFontProvider>);

impl egui::epaint::text::FontProvider for Fallback {
    fn font_for(&self, request: &egui::epaint::text::FallbackRequest<'_>) -> Option<FontInsert> {
        self.0.get_or_init(Default::default).font_for(request)
    }
}

struct Shown {
    window: Window,
    state: State,
    info: egui::ViewportInfo,
    screen: Box<dyn Screen>,
    canvas: Canvas,
    visible: bool,
}

struct Runner {
    ctx: Context,
    title: String,
    size: Vec2,
    by_the_tray: bool,
    proxy: EventLoopProxy<Event>,
    make: Option<Make>,
    shown: Option<Shown>,
    next: Option<Instant>,
    last: Instant,
    error: Option<Box<dyn Error>>,
}

/// Opens a borderless rounded window and returns once it is closed.
pub fn open(
    title: &str,
    size: Vec2,
    by_the_tray: bool,
    make: impl FnOnce(&Context) -> Box<dyn Screen> + 'static,
) -> Result<(), Box<dyn Error>> {
    let events = EventLoop::<Event>::with_user_event().build()?;
    let ctx = Context::default();
    look::style(&ctx)?;
    ctx.add_font_provider(Arc::new(Fallback::default()));
    let proxy = std::sync::Mutex::new(events.create_proxy());
    ctx.set_request_repaint_callback(move |info| {
        let _ = proxy.lock().unwrap().send_event(Event::Repaint(Instant::now().checked_add(info.delay)));
    });
    let mut runner = Runner {
        ctx,
        title: title.into(),
        size,
        by_the_tray,
        proxy: events.create_proxy(),
        make: Some(Box::new(make)),
        shown: None,
        next: None,
        last: Instant::now(),
        error: None,
    };
    events.run_app(&mut runner)?;
    runner.error.map_or(Ok(()), Err)
}

impl Runner {
    fn start(&mut self, events: &ActiveEventLoop) -> Result<(), Box<dyn Error>> {
        let Some(make) = self.make.take() else { return Ok(()) };
        let mut area = RECT::default();
        let scale = unsafe {
            SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&raw mut area as _), Default::default())?;
            GetDpiForSystem() as f32 / 96.0
        };
        let (from, to) = (
            egui::pos2(area.left as f32, area.top as f32) / scale,
            egui::pos2(area.right as f32, area.bottom as f32) / scale,
        );
        // Hidden until the first picture is ready.
        let mut viewport = egui::ViewportBuilder::default()
            .with_title(&self.title)
            .with_inner_size(self.size)
            .with_resizable(false)
            .with_decorations(false)
            .with_visible(false)
            .with_position(from + (to - from - self.size) / 2.0);
        if self.by_the_tray {
            viewport = viewport
                .with_position(to - self.size - vec2(12.0, 12.0))
                .with_taskbar(false)
                .with_always_on_top();
        }
        let window = egui_winit::create_window(&self.ctx, events, &viewport)?;
        window.set_window_icon(Icon::from_resource(1, None).ok());
        let round = DWMWCP_ROUND;
        unsafe {
            let (value, size) = (&raw const round as _, size_of_val(&round) as u32);
            let _ = DwmSetWindowAttribute(handle(&window)?, DWMWA_WINDOW_CORNER_PREFERENCE, value, size);
        }
        let scale = Some(window.scale_factor() as f32);
        let mut state = State::new(self.ctx.clone(), ViewportId::ROOT, events, scale, window.theme(), Some(1024));
        state.init_accesskit(events, &window, self.proxy.clone());
        let screen = make(&self.ctx);
        let (info, canvas) = Default::default();
        self.shown = Some(Shown { window, state, info, screen, canvas, visible: false });
        self.paint(events)
    }

    fn paint(&mut self, events: &ActiveEventLoop) -> Result<(), Box<dyn Error>> {
        let Some(s) = &mut self.shown else { return Ok(()) };
        (self.next, self.last) = (None, Instant::now());
        egui_winit::update_viewport_info(&mut s.info, &self.ctx, &s.window, !s.visible);
        let mut input = s.state.take_egui_input(&s.window);
        input.viewports.insert(ViewportId::ROOT, s.info.clone());
        s.info.events.clear();
        let mut out = self.ctx.run_ui(input, |ui| s.screen.ui(ui));
        s.state.handle_platform_output(&s.window, out.platform_output);
        for (_, view) in out.viewport_output {
            if view.commands.contains(&ViewportCommand::Close) {
                events.exit();
            }
            egui_winit::process_viewport_commands(&self.ctx, &mut s.info, view.commands, &s.window, &mut vec![]);
        }
        let size = s.window.inner_size();
        let scale = out.pixels_per_point;
        for (id, deltas) in &out.textures_delta.set {
            deltas.iter().for_each(|d| s.canvas.texture(*id, d));
        }
        s.canvas.draw(size.width as usize, size.height as usize, scale, &self.ctx.tessellate(out.shapes, scale));
        for id in &out.textures_delta.free {
            s.canvas.textures.remove(id);
        }
        out.textures_delta.clear();
        if !s.visible {
            s.visible = true;
            s.window.set_visible(true);
        }
        s.canvas.show(handle(&s.window)?);
        Ok(())
    }

    /// The earliest request wins, but never more often than `FRAME`.
    fn repaint(&mut self, at: Instant) {
        let at = at.max(self.last + FRAME);
        self.next = Some(self.next.map_or(at, |n| n.min(at)));
    }

    fn check(&mut self, events: &ActiveEventLoop, result: Result<(), Box<dyn Error>>) {
        if let Err(e) = result {
            self.error = Some(e);
            events.exit();
        }
    }
}

impl ApplicationHandler<Event> for Runner {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        let result = self.start(events);
        self.check(events, result);
    }

    fn user_event(&mut self, _: &ActiveEventLoop, event: Event) {
        let Some(s) = &mut self.shown else { return };
        let at = match event {
            Event::Repaint(at) => at,
            Event::Access(e) => {
                match e.window_event {
                    accesskit_winit::WindowEvent::InitialTreeRequested => self.ctx.enable_accesskit(),
                    accesskit_winit::WindowEvent::ActionRequested(r) => s.state.on_accesskit_action_request(r),
                    accesskit_winit::WindowEvent::AccessibilityDeactivated => self.ctx.disable_accesskit(),
                }
                Some(Instant::now())
            }
        };
        if let Some(at) = at {
            self.repaint(at);
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(s) = &mut self.shown else { return };
        match event {
            WindowEvent::CloseRequested => events.exit(),
            WindowEvent::RedrawRequested => {
                let result = self.paint(events);
                self.check(events, result);
            }
            event => {
                if s.state.on_window_event(&s.window, &event).repaint {
                    self.repaint(Instant::now());
                }
            }
        }
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        events.set_control_flow(match (self.next, &self.shown) {
            (Some(at), Some(s)) if at <= Instant::now() => {
                self.next = None;
                s.window.request_redraw();
                ControlFlow::Wait
            }
            (Some(at), _) => ControlFlow::WaitUntil(at),
            _ => ControlFlow::Wait,
        });
    }
}

fn handle(window: &Window) -> Result<HWND, Box<dyn Error>> {
    match window.window_handle()?.as_raw() {
        RawWindowHandle::Win32(h) => Ok(HWND(h.hwnd.get() as _)),
        _ => Err("not a Windows window".into()),
    }
}

/// Pixels as 0x00RRGGBB, the way Windows takes them.
#[derive(Default)]
struct Canvas {
    pixels: Vec<u32>,
    width: usize,
    height: usize,
    textures: HashMap<TextureId, ColorImage>,
}

impl Canvas {
    fn texture(&mut self, id: TextureId, delta: &ImageDelta) {
        let egui::ImageData::Color(new) = &delta.image;
        let Some([x, y]) = delta.pos else {
            self.textures.insert(id, (**new).clone());
            return;
        };
        let Some(old) = self.textures.get_mut(&id) else { return };
        for (i, row) in new.pixels().chunks_exact(new.resolution()[0]).enumerate() {
            let at = (y + i) * old.resolution()[0] + x;
            old.pixels_mut()[at..at + row.len()].copy_from_slice(row);
        }
    }

    fn draw(&mut self, width: usize, height: usize, scale: f32, shapes: &[ClippedPrimitive]) {
        (self.width, self.height) = (width, height);
        self.pixels.clear();
        self.pixels.resize(width * height, 0);
        for ClippedPrimitive { clip_rect: c, primitive } in shapes {
            let Primitive::Mesh(mesh) = primitive else { continue };
            let Some(texture) = self.textures.get(&mesh.texture_id) else { continue };
            let px = |v: f32, max: usize| ((v * scale).round().max(0.0) as usize).min(max) as i64;
            let clip = [px(c.min.x, width), px(c.min.y, height), px(c.max.x, width), px(c.max.y, height)];
            fill(&mut self.pixels, width, clip, scale, mesh, texture);
        }
    }

    fn show(&self, window: HWND) {
        let mut info = BITMAPINFO::default();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: self.width as i32,
            biHeight: -(self.height as i32), // the first row is the top one
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let (w, h) = (self.width as u32, self.height as u32);
        unsafe {
            let dc = GetDC(Some(window));
            SetDIBitsToDevice(dc, 0, 0, w, h, 0, 0, 0, h, self.pixels.as_ptr() as _, &info, DIB_RGB_COLORS);
            ReleaseDC(Some(window), dc);
        }
    }
}

/// Linear filtering, clamped at the borders.
fn sample(t: &ColorImage, u: f32, v: f32) -> [f32; 4] {
    let axis = |at: f32, size: usize| {
        let at = (at * size as f32 - 0.5).clamp(0.0, size as f32 - 1.0);
        (at as usize, (at as usize + 1).min(size - 1), at.fract())
    };
    let ((x0, x1, fx), (y0, y1, fy)) = (axis(u, t.resolution()[0]), axis(v, t.resolution()[1]));
    let at = |x: usize, y: usize| t.pixels()[y * t.resolution()[0] + x].to_array();
    let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
    std::array::from_fn(|i| {
        let mix = |p: u8, q: u8| p as f32 + (q as f32 - p as f32) * fx;
        let (top, low) = (mix(a[i], b[i]), mix(c[i], d[i]));
        (top + (low - top) * fy) / 255.0
    })
}

/// Triangles on a 1/256 pixel grid, with exact edges: neighbours never overlap and never leave a gap.
fn fill(pixels: &mut [u32], width: usize, clip: [i64; 4], scale: f32, mesh: &Mesh, texture: &ColorImage) {
    const ONE: i64 = 256;
    for corner in mesh.indices.chunks_exact(3) {
        let [a, mut b, mut c] = [0, 1, 2].map(|i| mesh.vertices[corner[i] as usize]);
        let grid = |v: &Vertex| [v.pos.x, v.pos.y].map(|p| (p * scale * ONE as f32).clamp(-1e7, 1e7).round() as i64);
        let (p, mut q, mut r) = (grid(&a), grid(&b), grid(&c));
        let mut area = (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
        if area == 0 {
            continue;
        }
        if area < 0 {
            (b, c, q, r, area) = (c, b, r, q, -area);
        }
        let values = |v: &Vertex| {
            let [r, g, b, a] = v.color.to_array().map(f32::from);
            [r, g, b, a, v.uv.x, v.uv.y]
        };
        let (va, vb, vc) = (values(&a), values(&b), values(&c));
        let flat_uv = a.uv == b.uv && a.uv == c.uv;
        let ink = sample(texture, a.uv.x, a.uv.y);
        let flat = (flat_uv && a.color == b.color && a.color == c.color)
            .then(|| std::array::from_fn::<f32, 4, _>(|i| va[i] * ink[i]));
        // How much b and c weigh at the centre of pixel (0, 0), and how that changes by one pixel.
        let weigh = |from: [i64; 2], to: [i64; 2]| {
            let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
            let at = dx * (ONE / 2 - from[1]) - dy * (ONE / 2 - from[0]);
            (at, -dy * ONE, dx * ONE)
        };
        let edges = [(p, q), (q, r), (r, p)].map(|(from, to)| {
            let (at, x, y) = weigh(from, to);
            let owns = to[1] < from[1] || to[1] == from[1] && to[0] > from[0];
            (at - i64::from(!owns), x, y)
        });
        let (wb, wc) = (weigh(r, p), weigh(p, q));
        let low = p[1].min(q[1]).min(r[1]).div_euclid(ONE).max(clip[1]);
        let high = (p[1].max(q[1]).max(r[1]).div_euclid(ONE) + 1).min(clip[3]);
        for y in low..high {
            let (mut x0, mut x1) = (clip[0], clip[2]);
            for (at, x, down) in edges {
                let here = at + down * y;
                match x {
                    0 if here < 0 => x1 = x0,
                    0 => {}
                    1.. => x0 = x0.max((-here).div_euclid(x) + i64::from((-here).rem_euclid(x) != 0)),
                    _ => x1 = x1.min(here.div_euclid(-x) + 1),
                }
            }
            if x0 >= x1 {
                continue;
            }
            let row = &mut pixels[y as usize * width..][x0 as usize..x1 as usize];
            if let Some(color) = flat {
                if color[3] >= 255.0 {
                    row.fill(u32::from_be_bytes([0, color[0] as u8, color[1] as u8, color[2] as u8]));
                } else {
                    row.iter_mut().for_each(|p| blend(p, color));
                }
                continue;
            }
            let part = |w: (i64, i64, i64)| (w.0 + w.1 * x0 + w.2 * y) as f32 / area as f32;
            let (fb, fc) = (part(wb), part(wc));
            let (sb, sc) = (wb.1 as f32 / area as f32, wc.1 as f32 / area as f32);
            let mut at: [f32; 6] = std::array::from_fn(|i| va[i] + (vb[i] - va[i]) * fb + (vc[i] - va[i]) * fc);
            let step: [f32; 6] = std::array::from_fn(|i| (vb[i] - va[i]) * sb + (vc[i] - va[i]) * sc);
            for p in row {
                let ink = if flat_uv { ink } else { sample(texture, at[4], at[5]) };
                blend(p, std::array::from_fn(|i| at[i] * ink[i]));
                at.iter_mut().zip(step).for_each(|(a, s)| *a += s);
            }
        }
    }
}

/// `color` is premultiplied, from 0 to 255.
fn blend(p: &mut u32, color: [f32; 4]) {
    if color == [0.0; 4] {
        return;
    }
    let keep = 1.0 - color[3] / 255.0;
    let mix = |shift: u32, c: f32| (((*p >> shift & 255) as f32 * keep + c + 0.5) as u32).min(255) << shift;
    *p = mix(16, color[0]) | mix(8, color[1]) | mix(0, color[2]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, Color32, Pos2, Rect};

    fn canvas(size: usize, mesh: Mesh) -> Canvas {
        let mut c = Canvas::default();
        c.textures.insert(TextureId::default(), ColorImage::filled([1, 1], Color32::WHITE));
        let clip_rect = Rect::from_min_max(pos2(2.0, 2.0), pos2(1e9, 1e9));
        c.draw(size, size, 1.0, &[ClippedPrimitive { clip_rect, primitive: Primitive::Mesh(mesh) }]);
        c
    }

    /// Half-transparent triangles around one point: a pixel drawn twice or never would show.
    #[test]
    fn neighbours_share_an_edge_without_gap_or_overlap() {
        let gray = Color32::from_rgba_premultiplied(64, 64, 64, 128);
        for turn in 0..50 {
            let mut mesh = Mesh::default();
            let vertex = |mesh: &mut Mesh, pos: Pos2| mesh.colored_vertex(pos, gray);
            vertex(&mut mesh, pos2(20.3, 19.7));
            for i in 0..7 {
                let angle = turn as f32 * 0.13 + i as f32 * std::f32::consts::TAU / 7.0;
                vertex(&mut mesh, pos2(20.3, 19.7) + Vec2::angled(angle) * 15.0);
            }
            (0..7).for_each(|i| mesh.add_triangle(0, 1 + i, 1 + (i + 1) % 7));
            let c = canvas(40, mesh);
            assert!(c.pixels.iter().all(|p| [0, 0x40_40_40].contains(p)), "turn {turn}");
            for (y, x) in (12..28).flat_map(|y| (12..28).map(move |x| (y, x))) {
                assert_eq!(c.pixels[y * 40 + x], 0x40_40_40, "hole at {x},{y}");
            }
        }
    }

    #[test]
    fn stays_inside_the_clip_and_the_window() {
        let mut mesh = Mesh::default();
        mesh.add_colored_rect(Rect::from_min_max(pos2(-1e6, -50.0), pos2(1e6, f32::INFINITY)), Color32::RED);
        mesh.add_colored_rect(Rect::from_min_max(pos2(f32::NAN, 3.0), pos2(5.0, 5.0)), Color32::GREEN);
        let c = canvas(10, mesh);
        assert_eq!(c.pixels[9 * 10 + 9], 0xFF_00_00);
        assert!((0..10).all(|i| c.pixels[i] == 0 && c.pixels[i * 10 + 1] == 0));
    }
}
