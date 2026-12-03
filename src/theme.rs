//! The app's look: one place for fonts, spacing, corner radii and the light and dark colours,
//! so every panel, list and dialog uses the same paddings and contrasts.

use std::sync::atomic::{AtomicBool, Ordering};

use egui::{Color32, CornerRadius, FontFamily, FontId, Margin, Shadow, Stroke, TextStyle, Vec2};

static DARK: AtomicBool = AtomicBool::new(false);

pub fn is_dark() -> bool {
    DARK.load(Ordering::Relaxed)
}

/// Spacing scale used by hand-made layouts.
pub const GAP: f32 = 8.0;
pub const PAD: i8 = 10;
pub const RADIUS: u8 = 6;

/// Colours that are not part of egui's own visuals.
pub struct Palette {
    /// Blue for everything that is not a main action: selection, links, highlights.
    pub accent: Color32,
    /// Magenta, only for important (main-action) buttons.
    pub primary: Color32,
    pub accent_soft: Color32,
    pub text: Color32,
    pub weak: Color32,
    pub border: Color32,
    pub panel: Color32,
    pub toolbar: Color32,
    pub strip: Color32,
    pub card: Color32,
    pub tab_active: Color32,
    pub tab_idle: Color32,
    pub ok: Color32,
    pub warn: Color32,
    pub danger: Color32,
}

pub fn pal() -> Palette {
    if is_dark() {
        Palette {
            accent: Color32::from_rgb(0x26, 0x64, 0xb4),
            primary: Color32::from_rgb(0xd6, 0x26, 0x7a),
            accent_soft: Color32::from_rgb(30, 52, 86),
            text: Color32::from_rgb(242, 244, 247),
            weak: Color32::from_rgb(146, 154, 166),
            border: Color32::from_rgb(64, 70, 80),
            panel: Color32::from_rgb(24, 26, 30),
            toolbar: Color32::from_rgb(30, 33, 38),
            strip: Color32::from_rgb(19, 21, 24),
            card: Color32::from_rgb(34, 37, 43),
            tab_active: Color32::from_rgb(13, 15, 17),
            tab_idle: Color32::from_rgb(36, 39, 45),
            ok: Color32::from_rgb(70, 200, 110),
            warn: Color32::from_rgb(255, 176, 60),
            danger: Color32::from_rgb(255, 95, 85),
        }
    } else {
        Palette {
            accent: Color32::from_rgb(0x26, 0x64, 0xb4),
            primary: Color32::from_rgb(0xd6, 0x26, 0x7a),
            accent_soft: Color32::from_rgb(214, 226, 242),
            text: Color32::from_rgb(28, 32, 38),
            weak: Color32::from_rgb(98, 106, 118),
            border: Color32::from_rgb(206, 211, 219),
            panel: Color32::from_rgb(244, 246, 249),
            toolbar: Color32::from_rgb(252, 252, 253),
            strip: Color32::from_rgb(232, 236, 241),
            card: Color32::from_rgb(255, 255, 255),
            tab_active: Color32::from_rgb(255, 255, 255),
            tab_idle: Color32::from_rgb(230, 234, 239),
            ok: Color32::from_rgb(25, 140, 70),
            warn: Color32::from_rgb(190, 110, 0),
            danger: Color32::from_rgb(200, 45, 40),
        }
    }
}

/// A readable sans-serif from the system for the interface (egui's fonts stay as fallback for icons).
pub fn install_fonts(fonts: &mut egui::FontDefinitions) {
    let candidates = [
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/google-noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/dejavu/DejaVuSans.ttf",
        "C:\\Windows\\Fonts\\segoeui.ttf",
    ];
    for p in candidates {
        if let Ok(bytes) = std::fs::read(p) {
            fonts.font_data.insert("uifont".into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
            if let Some(f) = fonts.families.get_mut(&FontFamily::Proportional) {
                f.insert(0, "uifont".into());
            }
            break;
        }
    }
}

fn widget_radius() -> CornerRadius {
    CornerRadius::same(RADIUS)
}

/// The card a menu of the menu bar (or of the "+") opens as: a little lighter than the bar,
/// rounded, with room around the entries.
pub fn menu_frame() -> egui::Frame {
    let p = pal();
    egui::Frame::new()
        .fill(tint(p.toolbar, p.text, 0.035))
        .stroke(Stroke::new(1.0, p.border.gamma_multiply(0.85)))
        .corner_radius(10)
        .inner_margin(Margin::same(6))
        .shadow(Shadow { offset: [0, 12], blur: 32, spread: 0, color: Color32::from_black_alpha(if is_dark() { 140 } else { 45 }) })
}

/// The entries of such a menu: higher rows, and the one under the pointer on a rounded field
/// without an outline.
pub fn menu_items(ui: &mut egui::Ui) {
    let p = pal();
    ui.set_min_width(240.0);
    ui.spacing_mut().button_padding = Vec2::new(12.0, 7.0);
    ui.spacing_mut().item_spacing.y = 2.0;
    let fill = tint(p.toolbar, p.text, 0.12);
    let w = &mut ui.visuals_mut().widgets;
    for s in [&mut w.hovered, &mut w.active, &mut w.open] {
        s.weak_bg_fill = fill;
        s.bg_fill = fill;
        s.bg_stroke = Stroke::NONE;
        s.corner_radius = CornerRadius::same(6);
    }
    w.inactive.corner_radius = CornerRadius::same(6);
    // the line between groups: fainter than a frame's border
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.border.gamma_multiply(0.6));
}

pub fn apply(ctx: &egui::Context, dark: bool) {
    DARK.store(dark, Ordering::Relaxed);
    let p = pal();
    let mut style = (*ctx.global_style()).clone();

    style.text_styles = [
        (TextStyle::Small, FontId::new(11.5, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(14.0, FontFamily::Proportional)),
        (TextStyle::Heading, FontId::new(18.0, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
    ]
    .into();

    let s = &mut style.spacing;
    s.item_spacing = Vec2::new(GAP, 6.0);
    s.button_padding = Vec2::new(10.0, 4.0);
    s.interact_size = Vec2::new(28.0, 26.0);
    s.window_margin = Margin::same(14);
    // menus and tooltips: a little more room around the text
    s.menu_margin = Margin::symmetric(8, 7);
    s.tooltip_width = 340.0;
    s.indent = 16.0;
    s.combo_width = 160.0;
    s.text_edit_width = 220.0;
    s.icon_width = 16.0;
    s.icon_width_inner = 9.0;
    s.icon_spacing = 6.0;
    s.slider_width = 160.0;

    let mut v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.panel_fill = p.panel;
    v.window_fill = if dark { Color32::from_rgb(30, 33, 38) } else { Color32::WHITE };
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    v.window_shadow = Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(if dark { 140 } else { 45 }) };
    v.popup_shadow = Shadow { offset: [0, 6], blur: 20, spread: 0, color: Color32::from_black_alpha(if dark { 150 } else { 40 }) };
    v.extreme_bg_color = if dark { Color32::from_rgb(14, 16, 18) } else { Color32::WHITE };
    v.text_edit_bg_color = Some(if dark { Color32::from_rgb(14, 16, 18) } else { Color32::WHITE });
    v.faint_bg_color = if dark { Color32::from_rgb(33, 36, 42) } else { Color32::from_rgb(247, 248, 250) };
    v.code_bg_color = if dark { Color32::from_rgb(40, 44, 51) } else { Color32::from_rgb(236, 239, 243) };
    v.hyperlink_color = p.accent;
    v.warn_fg_color = p.warn;
    v.error_fg_color = p.danger;
    v.weak_text_color = Some(p.weak);
    v.selection.bg_fill = if dark { p.accent } else { Color32::from_rgb(200, 216, 238) };
    v.selection.stroke = Stroke::new(1.0, if dark { Color32::from_rgb(220, 235, 255) } else { Color32::from_rgb(16, 64, 130) });
    v.striped = true;
    v.window_highlight_topmost = false;

    let w = &mut v.widgets;
    // Labels, separators and frames.
    w.noninteractive.bg_fill = v.window_fill;
    w.noninteractive.weak_bg_fill = v.window_fill;
    w.noninteractive.bg_stroke = Stroke::new(1.0, if dark { Color32::from_rgb(52, 57, 65) } else { Color32::from_rgb(222, 226, 232) });
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    w.noninteractive.corner_radius = widget_radius();
    // Buttons, text fields, check boxes at rest: a visible outline.
    let (rest, hover, press) = if dark {
        (Color32::from_rgb(44, 48, 56), Color32::from_rgb(56, 62, 72), Color32::from_rgb(66, 73, 85))
    } else {
        (Color32::from_rgb(255, 255, 255), Color32::from_rgb(236, 241, 248), Color32::from_rgb(220, 230, 244))
    };
    w.inactive.weak_bg_fill = rest;
    w.inactive.bg_fill = if dark { Color32::from_rgb(52, 57, 66) } else { Color32::from_rgb(226, 230, 236) };
    w.inactive.bg_stroke = Stroke::new(1.0, p.border);
    w.inactive.fg_stroke = Stroke::new(1.0, p.text);
    w.inactive.corner_radius = widget_radius();
    w.inactive.expansion = 0.0;
    w.hovered.weak_bg_fill = hover;
    w.hovered.bg_fill = hover;
    w.hovered.bg_stroke = Stroke::new(1.0, if dark { Color32::from_rgb(98, 140, 200) } else { Color32::from_rgb(140, 170, 210) });
    w.hovered.fg_stroke = Stroke::new(1.5, p.text);
    w.hovered.corner_radius = widget_radius();
    w.hovered.expansion = 0.0;
    w.active.weak_bg_fill = press;
    w.active.bg_fill = press;
    w.active.bg_stroke = Stroke::new(1.0, p.accent);
    w.active.fg_stroke = Stroke::new(1.5, p.text);
    w.active.corner_radius = widget_radius();
    w.active.expansion = 0.0;
    w.open.weak_bg_fill = if dark { Color32::from_rgb(38, 41, 47) } else { Color32::from_rgb(243, 245, 248) };
    w.open.bg_fill = press;
    w.open.bg_stroke = Stroke::new(1.0, p.accent);
    w.open.fg_stroke = Stroke::new(1.0, p.text);
    w.open.corner_radius = widget_radius();

    style.visuals = v;
    let theme = if dark { egui::Theme::Dark } else { egui::Theme::Light };
    ctx.set_style_of(theme, style);
    ctx.set_theme(theme);
}

/// A button of a question window: the main action, a dangerous one, or a plain one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Btn {
    Primary,
    Danger,
    Plain,
}

/// The top of a question window: a round colored symbol, the title, and a smaller line under it.
pub fn ask_header(ui: &mut egui::Ui, icon: &str, color: Color32, title: &str, sub: &str) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(40.0), egui::Sense::hover());
        ui.painter().circle_filled(rect.center(), 20.0, color.gamma_multiply(0.18));
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, icon, FontId::proportional(20.0), color);
        ui.add_space(6.0);
        ui.vertical(|ui| {
            ui.add_space(2.0);
            ui.label(egui::RichText::new(title).size(18.0).strong().color(pal().text));
            if !sub.is_empty() {
                ui.label(egui::RichText::new(sub).color(pal().weak));
            }
        });
    });
    ui.add_space(10.0);
}

/// A softly tinted box for details in a question window (names, text, a list).
pub fn ask_box(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let fill = if is_dark() { Color32::from_white_alpha(10) } else { Color32::from_black_alpha(12) };
    egui::Frame::new().fill(fill).corner_radius(8).inner_margin(Margin::same(12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
}

/// The buttons of a question window, right-aligned, in the order given (the main one last);
/// returns the index of the clicked one.
pub fn ask_buttons(ui: &mut egui::Ui, buttons: &[(&str, Btn)]) -> Option<usize> {
    let p = pal();
    let mut out = None;
    ui.add_space(14.0);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        for (i, (text, kind)) in buttons.iter().enumerate().rev() {
            let b = match kind {
                Btn::Primary => egui::Button::new(egui::RichText::new(*text).strong().color(Color32::WHITE)).fill(p.primary).stroke(Stroke::NONE),
                Btn::Danger => egui::Button::new(egui::RichText::new(*text).strong().color(Color32::WHITE)).fill(p.danger).stroke(Stroke::NONE),
                Btn::Plain => egui::Button::new(*text),
            };
            if ui.add(b.corner_radius(6).min_size(Vec2::new(100.0, 30.0))).clicked() {
                out = Some(i);
            }
        }
    });
    out
}

/// A text field in a question window: full width, a little taller, with the keyboard.
pub fn ask_field(ui: &mut egui::Ui, text: &mut String) -> egui::Response {
    let r = ui.add(egui::TextEdit::singleline(text).desired_width(f32::INFINITY).margin(Margin::symmetric(8, 6)));
    r.request_focus();
    r
}

/// One entry of our own right-click menus: full width, the blue fill of the toolbar under the
/// pointer, gray when not available.
pub fn menu_item(ui: &mut egui::Ui, text: &str, enabled: bool, width: f32) -> egui::Response {
    let p = pal();
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    // as wide as the menu, at least as wide as its own text
    let text_w = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(14.0), p.text).size().x;
    let (rect, r) = ui.allocate_exact_size(Vec2::new(width.max(text_w + 24.0).max(ui.min_rect().width()), 26.0), sense);
    let hot = enabled && r.hovered();
    if hot {
        let fill = if r.is_pointer_button_down_on() { tint(p.accent, Color32::BLACK, 0.15) } else { p.accent };
        ui.painter().rect_filled(rect, 5.0, fill);
    }
    let color = if hot { Color32::WHITE } else if enabled { p.text } else { p.weak.gamma_multiply(0.7) };
    ui.painter().text(rect.left_center() + Vec2::new(10.0, 0.0), egui::Align2::LEFT_CENTER, text, egui::FontId::proportional(14.0), color);
    if hot {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    r
}

/// A filled button for the main action of a dialog or page.
pub fn primary(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let p = pal();
    ui.add(egui::Button::new(egui::RichText::new(text).color(Color32::WHITE).strong()).fill(p.primary).stroke(Stroke::NONE))
}

/// The small colored label of a connection type ("SSH", "FTPS"), its left edge at `left`, centered
/// on that height. Returns where it was painted.
pub fn kind_badge(painter: &egui::Painter, left: egui::Pos2, label: &str, rgb: [u8; 3]) -> egui::Rect {
    let (p, dark) = (pal(), is_dark());
    let base = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
    let badge = egui::Rect::from_min_size(egui::pos2(left.x, left.y - 8.0), egui::Vec2::new(36.0, 16.0));
    painter.rect_filled(badge, 4.0, tint(p.card, base, if dark { 0.18 } else { 0.16 }));
    let text = if dark { base } else { tint(base, Color32::BLACK, 0.45) };
    painter.text(badge.center(), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(9.5), text);
    badge
}

/// Icon color of toolbar and sidebar buttons at rest: neutral, the blue is kept for hover.
pub fn icon_rest() -> Color32 {
    if is_dark() { Color32::from_rgb(213, 218, 226) } else { Color32::from_rgb(58, 65, 75) }
}

/// Mixes `over` into `base`: 0.0 gives `base`, 1.0 gives `over` (clamped).
pub fn tint(base: Color32, over: Color32, amount: f32) -> Color32 {
    let t = amount.clamp(0.0, 1.0);
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    Color32::from_rgb(mix(base.r(), over.r()), mix(base.g(), over.g()), mix(base.b(), over.b()))
}

/// Outline of a rounded rectangle as points, for the dashed card of sessions without a folder.
pub fn rounded_path(rect: egui::Rect, r: f32) -> Vec<egui::Pos2> {
    use std::f32::consts::FRAC_PI_2;
    let corners = [
        (rect.right_top() + Vec2::new(-r, r), -FRAC_PI_2),
        (rect.right_bottom() + Vec2::new(-r, -r), 0.0),
        (rect.left_bottom() + Vec2::new(r, -r), FRAC_PI_2),
        (rect.left_top() + Vec2::new(r, r), 2.0 * FRAC_PI_2),
    ];
    let mut pts = Vec::new();
    for (c, start) in corners {
        for k in 0..=6 {
            let a = start + FRAC_PI_2 * k as f32 / 6.0;
            pts.push(c + Vec2::new(a.cos(), a.sin()) * r);
        }
    }
    pts.push(pts[0]);
    pts
}

/// Logo colors: magenta at the top left, blue at the bottom right.
pub const LOGO_FROM: Color32 = Color32::from_rgb(0xd6, 0x26, 0x7a);
pub const LOGO_TO: Color32 = Color32::from_rgb(0x26, 0x64, 0xb4);

/// The app badge: a rounded square with a diagonal magenta→blue gradient and a white sign.
pub fn logo(painter: &egui::Painter, rect: egui::Rect, rounding: f32, glyph: &str, font: FontId) {
    let span = rect.width() + rect.height();
    let color_at = |p: egui::Pos2| tint(LOGO_FROM, LOGO_TO, ((p.x - rect.left()) + (p.y - rect.top())) / span);
    // A fan from the center: the outline is convex, so this fills it, and the colors blend per vertex.
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.center(), color_at(rect.center()));
    let outline = rounded_path(rect, rounding);
    for p in &outline {
        mesh.colored_vertex(*p, color_at(*p));
    }
    for i in 1..outline.len() as u32 {
        mesh.add_triangle(0, i, i + 1);
    }
    painter.add(egui::Shape::mesh(mesh));
    // A thin edge in the blended color smooths the mesh outline (meshes are not anti-aliased).
    for w in outline.windows(2) {
        let c = color_at(w[0].lerp(w[1], 0.5));
        painter.line_segment([w[0], w[1]], Stroke::new(1.0, c));
    }
    painter.text(rect.center(), egui::Align2::CENTER_CENTER, glyph, font, Color32::WHITE);
}

/// The window and taskbar icon: the badge with a white ">_" drawn into a 64×64 image.
pub fn app_icon() -> egui::IconData {
    app_icon_sized(64)
}

/// The same badge drawn at `n`×`n` pixels (the macOS app icon uses 1024).
pub fn app_icon_sized(n: usize) -> egui::IconData {
    const N: usize = 64;
    // Drawn in the coordinates of the 64 px icon; each pixel of the bigger image maps back to them.
    let k = N as f32 / n as f32;
    let (r, pad) = (14.0f32, 2.0f32);
    let seg = |p: (f32, f32), a: (f32, f32), b: (f32, f32)| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        ((p.0 - a.0 - t * dx).powi(2) + (p.1 - a.1 - t * dy).powi(2)).sqrt()
    };
    let mut rgba = vec![0u8; n * n * 4];
    for y in 0..n {
        for x in 0..n {
            let p = ((x as f32 + 0.5) * k, (y as f32 + 0.5) * k);
            // Distance outside the rounded square (negative inside), for soft edges.
            let (lo, hi) = (pad + r, N as f32 - pad - r);
            let q = ((p.0.clamp(lo, hi) - p.0).abs(), (p.1.clamp(lo, hi) - p.1).abs());
            let outside = (q.0 * q.0 + q.1 * q.1).sqrt() - r;
            let cover = (0.5 * k - outside).clamp(0.0, k) / k;
            if cover <= 0.0 {
                continue;
            }
            let mut c = tint(LOGO_FROM, LOGO_TO, (p.0 + p.1) / (2.0 * N as f32));
            // ">" and "_" as thick strokes.
            let d = seg(p, (18.0, 20.0), (30.0, 32.0)).min(seg(p, (30.0, 32.0), (18.0, 44.0))).min(seg(p, (35.0, 44.0), (47.0, 44.0)));
            let ink = ((3.5 - d) / k).clamp(0.0, 1.0);
            c = tint(c, Color32::WHITE, ink);
            let i = (y * n + x) * 4;
            rgba[i..i + 4].copy_from_slice(&[c.r(), c.g(), c.b(), (cover * 255.0) as u8]);
        }
    }
    egui::IconData { rgba, width: n as u32, height: n as u32 }
}

pub fn card() -> egui::Frame {
    let p = pal();
    egui::Frame::new().fill(p.card).stroke(Stroke::new(1.0, p.border)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(PAD))
}

/// A section title inside dialogs and the sidebar.
pub fn section(ui: &mut egui::Ui, text: &str) {
    ui.add_space(2.0);
    ui.label(egui::RichText::new(text).strong().size(14.5).color(pal().text));
    ui.add_space(2.0);
}

/// A row of tabs drawn as a segmented control.
pub fn segmented(ui: &mut egui::Ui, current: &mut u8, items: &[(u8, String)]) {
    let p = pal();
    egui::Frame::new().fill(if is_dark() { Color32::from_rgb(22, 24, 28) } else { Color32::from_rgb(232, 236, 241) }).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(3)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (id, label) in items {
                let sel = *current == *id;
                let text = egui::RichText::new(label).color(if sel { p.text } else { p.weak });
                let b = egui::Button::new(if sel { text.strong() } else { text }).fill(if sel { p.card } else { Color32::TRANSPARENT }).stroke(if sel { Stroke::new(1.0, p.border) } else { Stroke::NONE }).corner_radius(CornerRadius::same(6));
                if ui.add(b).clicked() {
                    *current = *id;
                }
            }
        });
    });
}

/// A dialog in front of everything, with even padding and a dimmed background.
pub fn modal(id: egui::Id) -> egui::Modal {
    let p = pal();
    let fill = if is_dark() { Color32::from_rgb(30, 33, 38) } else { Color32::WHITE };
    egui::Modal::new(id)
        .frame(
            egui::Frame::new()
                .fill(fill)
                .stroke(Stroke::new(1.0, p.border))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(22))
                .shadow(Shadow { offset: [0, 10], blur: 30, spread: 0, color: Color32::from_black_alpha(if is_dark() { 160 } else { 60 }) }),
        )
        .backdrop_color(Color32::from_black_alpha(if is_dark() { 150 } else { 110 }))
}

/// Escape was pressed this frame (and is taken, so nothing else reacts to it).
pub fn escape(ctx: &egui::Context) -> bool {
    ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn app_icon_shape() {
        let icon = app_icon();
        assert_eq!((icon.width, icon.height, icon.rgba.len()), (64, 64, 64 * 64 * 4));
        let px = |x: usize, y: usize| &icon.rgba[(y * 64 + x) * 4..(y * 64 + x) * 4 + 4];
        assert_eq!(px(0, 0)[3], 0, "corners are transparent");
        assert_eq!(px(10, 50)[3], 255, "inside is opaque");
        assert_eq!(px(40, 44), &[255, 255, 255, 255], "the underscore is white");
    }
    #[test]
    fn big_app_icon_is_the_same_badge() {
        let icon = app_icon_sized(1024);
        assert_eq!((icon.width, icon.height, icon.rgba.len()), (1024, 1024, 1024 * 1024 * 4));
        let px = |x: usize, y: usize| &icon.rgba[(y * 1024 + x) * 4..(y * 1024 + x) * 4 + 4];
        assert_eq!(px(0, 0)[3], 0, "corners are transparent");
        assert_eq!(px(160, 800)[3], 255, "inside is opaque");
        assert_eq!(px(640, 704), &[255, 255, 255, 255], "the underscore is white");
        assert_eq!(app_icon_sized(64).rgba, app_icon().rgba);
    }
    /// Writes macos/icon-1024.png for the Mac app (run by hand after changing the icon).
    #[test]
    #[ignore = "writes macos/icon-1024.png"]
    fn write_mac_icon() {
        let icon = app_icon_sized(1024);
        let img = image::RgbaImage::from_raw(icon.width, icon.height, icon.rgba).unwrap();
        img.save(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("macos/icon-1024.png")).unwrap();
    }
    #[test]
    fn tint_mixes() {
        let a = Color32::from_rgb(0, 0, 0);
        let b = Color32::from_rgb(200, 100, 50);
        assert_eq!(tint(a, b, 0.5), Color32::from_rgb(100, 50, 25));
        assert_eq!(tint(a, b, 2.0), b);
    }
}
