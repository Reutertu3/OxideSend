//! The Oxide suite's tokens (OxideGroundControl: DESIGN.md, src/ui/theme.rs) as warm glass, a little more muted.
use eframe::egui::{
    self, epaint::Vertex, pos2, vec2, Align, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Frame, Margin, Mesh, Pos2, Rect, RichText, Shadow, Stroke, StrokeKind, TextStyle, Vec2,
};
use std::sync::Arc;

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub const SURFACE: Color32 = hex(0x2A2A23);
pub const TEXT: Color32 = hex(0xF7EDDC);
pub const MUTED: Color32 = hex(0xC9C0B0);
pub const COMMAND: Color32 = hex(0xE0A184);
pub const COMMAND_FILL: Color32 = hex(0x96492F);
pub const CAUTION: Color32 = hex(0xCFA25C);
pub const ENGAGED: Color32 = hex(0xA3B085);
pub const WARNING: Color32 = hex(0xF2A09A);
/// One stable tint per device.
const TINTS: [Color32; 5] = [
    hex(0x96553F),
    hex(0x9C7046),
    hex(0x8C7A45),
    hex(0x66714F),
    hex(0x76695A),
];

const RADIUS_PANEL: u8 = 14;
const RADIUS_CONTROL: u8 = 8;
const CONTROL_HEIGHT: f32 = if cfg!(target_os = "android") { 44.0 } else { 34.0 };
/// Phones are read at arm's length.
pub const BODY: f32 = if cfg!(target_os = "android") { 16.0 } else { 14.0 };
pub const SMALL: f32 = if cfg!(target_os = "android") { 13.0 } else { 12.0 };
const PADDING: Vec2 = vec2(14.0, 6.0);

fn cream(alpha: f32) -> Color32 {
    TEXT.gamma_multiply(alpha)
}

fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut add = |name: &str, bytes: &'static [u8]| {
        fonts
            .font_data
            .insert(name.into(), Arc::new(FontData::from_static(bytes)));
    };
    add("b612", include_bytes!("../assets/B612-Regular.ttf"));
    add("b612-bold", include_bytes!("../assets/B612-Bold.ttf"));
    // egui's own fonts stay behind B612 for the symbols it lacks.
    let regular = fonts.families.entry(FontFamily::Proportional).or_default();
    regular.insert(0, "b612".into());
    let mut strong = regular.clone();
    strong[0] = "b612-bold".into();
    fonts.families.insert(bold(), strong);
    ctx.set_fonts(fonts);

    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(SMALL)),
            (TextStyle::Body, FontId::proportional(BODY)),
            (TextStyle::Button, FontId::proportional(BODY)),
            (TextStyle::Heading, FontId::new(BODY + 4.0, bold())),
            (TextStyle::Monospace, FontId::monospace(BODY)),
        ]
        .into();
        style.animation_time = 0.08;
        style.interaction.selectable_labels = false;
        let s = &mut style.spacing;
        s.item_spacing = Vec2::splat(8.0);
        s.button_padding = PADDING;
        s.interact_size = vec2(40.0, CONTROL_HEIGHT);
        s.icon_width = 20.0;
        s.icon_width_inner = 12.0;
        s.scroll = egui::style::ScrollStyle::thin();

        let v = &mut style.visuals;
        v.dark_mode = true;
        v.panel_fill = SURFACE;
        v.extreme_bg_color = Color32::from_black_alpha(90);
        v.selection.bg_fill = COMMAND_FILL;
        v.selection.stroke = Stroke::new(1.0, TEXT);
        v.text_cursor.stroke = Stroke::new(2.0, COMMAND);
        let w = &mut v.widgets;
        w.noninteractive.bg_stroke = Stroke::new(1.0, cream(0.16));
        w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        for (state, fill, stroke) in [
            (&mut w.inactive, 0.07, 0.36),
            (&mut w.hovered, 0.14, 0.55),
            (&mut w.active, 0.22, 0.75),
            (&mut w.open, 0.14, 0.55),
        ] {
            state.corner_radius = CornerRadius::same(RADIUS_CONTROL);
            state.weak_bg_fill = cream(fill);
            state.bg_fill = cream(fill);
            state.bg_stroke = Stroke::new(1.0, cream(stroke));
            state.fg_stroke = Stroke::new(1.0, TEXT);
            state.expansion = 0.0;
        }
    });
}

pub fn panel() -> Frame {
    Frame::new()
        .fill(Color32::from_rgba_unmultiplied(42, 42, 35, 120))
        .stroke(Stroke::new(1.0, cream(0.18)))
        .corner_radius(RADIUS_PANEL)
        .inner_margin(Margin::same(16))
}

/// Sits above other text, so it needs more body than a panel to stay readable.
pub fn dialog() -> Frame {
    let shadow = Shadow {
        offset: [0, 10],
        blur: 32,
        spread: 0,
        color: Color32::from_black_alpha(90),
    };
    panel()
        .fill(Color32::from_rgba_unmultiplied(44, 43, 36, 244))
        .inner_margin(Margin::same(20))
        .shadow(shadow)
}

/// A dark inset for text the user wrote or received.
pub fn well() -> Frame {
    Frame::new()
        .fill(Color32::from_black_alpha(90))
        .corner_radius(RADIUS_CONTROL)
        .inner_margin(Margin::symmetric(12, 10))
}

pub fn title(text: impl Into<String>) -> RichText {
    RichText::new(text).heading()
}

pub fn strong(text: impl Into<String>) -> RichText {
    RichText::new(text).family(bold())
}

pub fn muted(text: impl Into<String>) -> RichText {
    RichText::new(text).color(MUTED)
}

pub fn primary(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).color(TEXT)).fill(COMMAND_FILL)
}

/// A secondary action that should not compete with the framed buttons.
pub fn quiet(text: &str) -> egui::Button<'_> {
    egui::Button::new(muted(text)).frame_when_inactive(false)
}

pub fn button_width(ui: &egui::Ui, text: &str) -> f32 {
    let font = TextStyle::Button.resolve(ui.style());
    ui.painter().layout_no_wrap(text.into(), font, TEXT).size().x + 2.0 * PADDING.x
}

/// What the glass lets through: soft light in the suite's rust, amber and olive.
/// The light is smooth already, so translucent panels need no blur pass.
pub fn backdrop(painter: &egui::Painter, area: Rect) {
    painter.rect_filled(area, 0.0, SURFACE);
    let long = area.width().max(area.height());
    for (at, radius, color, strength) in [
        (vec2(0.22, 0.12), vec2(0.44, 0.32), hex(0x8A4F3B), 0.62),
        (vec2(1.0, 0.3), vec2(0.4, 0.34), hex(0x8F7043), 0.5),
        (vec2(0.74, 1.04), vec2(0.56, 0.46), hex(0x5F6A4B), 0.7),
        (vec2(-0.04, 1.0), vec2(0.34, 0.28), hex(0x6E4232), 0.5),
    ] {
        painter.add(glow(area.min + at * area.size(), radius * long, color, strength));
    }
}

fn glow(center: Pos2, radius: Vec2, color: Color32, strength: f32) -> Mesh {
    const RINGS: u32 = 16;
    const STEPS: u32 = 48;
    let mut mesh = Mesh::default();
    let vertex = |pos, color| Vertex {
        pos,
        uv: egui::epaint::WHITE_UV,
        color,
    };
    mesh.vertices.push(vertex(center, color.gamma_multiply(strength)));
    for ring in 1..=RINGS {
        let t = ring as f32 / RINGS as f32;
        let fade = (1.0 - t * t * (3.0 - 2.0 * t)) * strength;
        for step in 0..STEPS {
            let angle = step as f32 / STEPS as f32 * std::f32::consts::TAU;
            mesh.vertices.push(vertex(
                center + Vec2::angled(angle) * radius * t,
                color.gamma_multiply(fade),
            ));
        }
    }
    for step in 0..STEPS {
        let next = (step + 1) % STEPS;
        mesh.add_triangle(0, 1 + step, 1 + next);
        for ring in 1..RINGS {
            let (inner, outer) = (1 + (ring - 1) * STEPS, 1 + ring * STEPS);
            mesh.add_triangle(inner + step, outer + step, outer + next);
            mesh.add_triangle(inner + step, outer + next, inner + next);
        }
    }
    mesh
}

/// Rust, amber, olive: commanded, under way, arrived. The tip's colour tells how far along it is.
const RAMP: [(f32, Color32); 3] = [(0.0, COMMAND_FILL), (0.6, CAUTION), (1.0, ENGAGED)];

fn ramp(at: f32) -> Color32 {
    let [(_, a), (middle, b), (_, c)] = RAMP;
    if at < middle {
        a.lerp_to_gamma(b, at / middle)
    } else {
        b.lerp_to_gamma(c, (at - middle) / (1.0 - middle))
    }
}

/// The same colours around a device, clockwise from the top.
fn gauge(painter: &egui::Painter, center: Pos2, radius: f32, done: f32) {
    const STEPS: usize = 90;
    painter.circle_stroke(center, radius, Stroke::new(4.0, Color32::from_black_alpha(100)));
    let at = |step: usize| {
        let t = step as f32 / STEPS as f32;
        center + Vec2::angled((t - 0.25) * std::f32::consts::TAU) * radius
    };
    for step in 0..(done * STEPS as f32).round() as usize {
        let stroke = Stroke::new(4.0, ramp(step as f32 / STEPS as f32));
        // Each piece overlaps the next, which hides the joints.
        painter.line_segment([at(step), at(step + 1) + (at(step + 1) - at(step)) * 0.2], stroke);
    }
}

pub fn progress(ui: &mut egui::Ui, done: f32) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), egui::Sense::hover());
    response.widget_info(|| {
        let label = format!("{:.0} percent", done * 100.0);
        egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, label)
    });
    ui.painter().rect_filled(rect, 2.0, Color32::from_black_alpha(100));
    let mut mesh = Mesh::default();
    for pair in RAMP.windows(2) {
        let ((from, a), (to, _)) = (pair[0], pair[1]);
        if done <= from {
            break;
        }
        let end = done.min(to);
        let tip = ramp(end);
        let base = mesh.vertices.len() as u32;
        for (x, color) in [(from, a), (end, tip)] {
            let x = rect.left() + rect.width() * x;
            mesh.colored_vertex(pos2(x, rect.top()), color);
            mesh.colored_vertex(pos2(x, rect.bottom()), color);
        }
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base + 1, base + 2, base + 3);
    }
    ui.painter().add(mesh);
}

const DEVICE: Vec2 = vec2(if cfg!(target_os = "android") { 120.0 } else { 112.0 }, 142.0);

pub struct Device<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub detail: &'a str,
    pub kind: Option<&'a str>,
    /// Something is waiting to be sent, so this is what to press next.
    pub target: bool,
    pub progress: Option<f32>,
}

/// A device as a round instrument in its own tint, with a gauge while files are moving.
pub fn device(ui: &mut egui::Ui, device: &Device) -> egui::Response {
    let Device { id, name, detail, .. } = *device;
    let (rect, response) = ui.allocate_exact_size(DEVICE, egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Send to {name}, {detail}")));
    if response.hovered() || response.has_focus() {
        ui.painter()
            .rect_filled(rect, RADIUS_PANEL, ui.style().interact(&response).weak_bg_fill);
    }
    if response.has_focus() {
        ui.painter()
            .rect_stroke(rect, RADIUS_PANEL, Stroke::new(2.0, COMMAND), StrokeKind::Inside);
    }
    let tint = TINTS[id.bytes().map(usize::from).sum::<usize>() % TINTS.len()];
    let painter = ui.painter_at(rect);
    let center = pos2(rect.center().x, rect.top() + 46.0);
    let edge = Stroke::new(2.0, tint.lerp_to_gamma(TEXT, 0.4));
    painter.circle(center, 34.0, SURFACE.lerp_to_gamma(tint, 0.7), edge);
    if let Some(done) = device.progress {
        gauge(&painter, center, 41.0, done);
    } else if device.target {
        painter.circle_stroke(center, 41.0, Stroke::new(2.0, COMMAND));
    }
    symbol(&painter, center, device.kind);
    for (y, text, font, color) in [
        (94.0, name, FontId::new(BODY, bold()), TEXT),
        (117.0, detail, FontId::proportional(SMALL), MUTED),
    ] {
        let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 8.0);
        let galley = painter.layout_job(job);
        painter.galley(
            pos2(rect.center().x - galley.size().x / 2.0, rect.top() + y),
            galley,
            color,
        );
    }
    response.on_hover_text(name)
}

fn symbol(painter: &egui::Painter, center: Pos2, kind: Option<&str>) {
    let line = Stroke::new(1.8, TEXT);
    let frame = |at: Pos2, size: Vec2| {
        painter.rect_stroke(Rect::from_center_size(at, size), 3.0, line, StrokeKind::Middle);
    };
    match kind {
        Some("mobile") => {
            frame(center, vec2(14.0, 25.0));
            painter.hline(center.x - 1.5..=center.x + 1.5, center.y + 8.5, line);
        }
        Some("server" | "headless") => {
            for y in [-6.0, 6.0] {
                frame(center + vec2(0.0, y), vec2(24.0, 9.0));
                painter.circle_filled(center + vec2(-7.0, y), 1.4, TEXT);
            }
        }
        // LocalSend shows unknown kinds as a desktop too.
        _ => {
            frame(center - vec2(0.0, 2.5), vec2(26.0, 17.0));
            painter.vline(center.x, center.y + 6.0..=center.y + 11.0, line);
            painter.hline(center.x - 5.0..=center.x + 5.0, center.y + 11.0, line);
        }
    }
}

/// Direction and result at a glance: up is sent, down is received, a cross did not arrive.
pub fn badge(ui: &mut egui::Ui, incoming: bool, color: Color32, failed: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(30.0), egui::Sense::hover());
    let (painter, c) = (ui.painter(), rect.center());
    painter.circle(
        c,
        14.0,
        color.gamma_multiply(0.16),
        Stroke::new(1.0, color.gamma_multiply(0.6)),
    );
    let line = Stroke::new(1.8, color);
    if failed {
        for x in [-4.0, 4.0] {
            painter.line_segment([c + vec2(-x, -4.0), c + vec2(x, 4.0)], line);
        }
        return;
    }
    let tip = if incoming { 6.0 } else { -6.0 };
    painter.vline(c.x, c.y - 6.0..=c.y + 6.0, line);
    for x in [-4.5, 4.5] {
        painter.line_segment([c + vec2(0.0, tip), c + vec2(x, tip * 0.25)], line);
    }
}

/// Covers the window while files hover over it: all of it takes them.
pub fn drop_target(ctx: &egui::Context) {
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop")));
    let area = ctx.content_rect();
    painter.rect_filled(area, 0.0, Color32::from_black_alpha(150));
    let edge = Stroke::new(2.0, COMMAND);
    painter.rect_stroke(area.shrink(16.0), RADIUS_PANEL, edge, StrokeKind::Inside);
    let font = FontId::new(22.0, bold());
    painter.text(area.center(), egui::Align2::CENTER_CENTER, "Drop to add", font, TEXT);
}

#[derive(Clone, Copy)]
pub enum Icon {
    Close,
    Hide,
    Settings,
}

/// A square button with a drawn symbol. `name` is its tooltip and accessible name.
pub fn icon_button(ui: &mut egui::Ui, icon: Icon, name: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(CONTROL_HEIGHT), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    let v = ui.style().interact(&response);
    let painter = ui.painter();
    let c = rect.center();
    let line = Stroke::new(1.6, TEXT);
    match icon {
        Icon::Close => {
            if response.hovered() || response.has_focus() {
                painter.rect_filled(rect, RADIUS_CONTROL, v.weak_bg_fill);
            }
            for x in [-5.0, 5.0] {
                painter.line_segment([c + vec2(-x, -5.0), c + vec2(x, 5.0)], line);
            }
        }
        Icon::Hide => {
            painter.rect(rect, RADIUS_CONTROL, v.weak_bg_fill, v.bg_stroke, StrokeKind::Inside);
            painter.vline(c.x, c.y - 8.0..=c.y + 2.0, line);
            for x in [-4.0, 4.0] {
                painter.line_segment([c + vec2(0.0, 2.0), c + vec2(x, -2.0)], line);
            }
            painter.hline(c.x - 8.0..=c.x + 8.0, c.y + 7.0, line);
        }
        Icon::Settings => {
            painter.rect(rect, RADIUS_CONTROL, v.weak_bg_fill, v.bg_stroke, StrokeKind::Inside);
            for (y, knob) in [(-4.5, 3.5), (4.5, -3.5)] {
                painter.hline(c.x - 8.0..=c.x + knob - 3.0, c.y + y, line);
                painter.hline(c.x + knob + 3.0..=c.x + 8.0, c.y + y, line);
                painter.circle_stroke(c + vec2(knob, y), 3.0, line);
            }
        }
    }
    response.on_hover_text(name)
}

/// Text on the left, buttons on the right. `right` is laid out from the right edge.
pub fn heading(ui: &mut egui::Ui, text: &str, right: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.label(strong(text).size(BODY + 1.0));
        ui.with_layout(egui::Layout::right_to_left(Align::Center), right);
    });
}
