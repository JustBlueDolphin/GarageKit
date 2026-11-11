//! The YFT Livery Maker look: its palette, Segoe UI, rounded cards, numbered steps, accent
//! buttons, switches and segmented controls.

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Response, RichText, Sense, Stroke, TextStyle, Theme, Ui, Vec2};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub struct Palette {
    pub window: Color32,
    pub header: Color32,
    pub card: Color32,
    pub input: Color32,
    pub input_hover: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub faint: Color32,
    pub accent: Color32,
    pub good: Color32,
    pub warn: Color32,
    pub bad: Color32,
    pub info: Color32,
    pub selection: Color32,
    pub grid: Color32,
}

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub const DARK: Palette = Palette {
    window: hex(0x0E1014),
    header: hex(0x0A0C0F),
    card: hex(0x161920),
    input: hex(0x1E222A),
    input_hover: hex(0x262B35),
    border: hex(0x2A2F39),
    text: hex(0xE8EAEE),
    muted: hex(0x99A1AE),
    faint: hex(0x5D6471),
    accent: hex(0xF0533A),
    good: hex(0x43D18D),
    warn: hex(0xF4B04A),
    bad: hex(0xFF6B6B),
    info: hex(0x6FA8FF),
    selection: hex(0x352321),
    grid: hex(0x1A1D24),
};

pub const LIGHT: Palette = Palette {
    window: hex(0xF2F3F6),
    header: hex(0xFFFFFF),
    card: hex(0xFFFFFF),
    input: hex(0xF4F5F8),
    input_hover: hex(0xEBEDF1),
    border: hex(0xDCDFE5),
    text: hex(0x1A1D23),
    muted: hex(0x5D6472),
    faint: hex(0x9AA1AD),
    accent: hex(0xE2482C),
    good: hex(0x13864A),
    warn: hex(0xB25A06),
    bad: hex(0xC0392B),
    info: hex(0x2563C9),
    selection: hex(0xFFEAE4),
    grid: hex(0xF6F7F9),
};

static DARK_MODE: AtomicBool = AtomicBool::new(true);

/// The palette in use (set by [`use_dark`]).
pub fn pal() -> &'static Palette {
    if DARK_MODE.load(Ordering::Relaxed) { &DARK } else { &LIGHT }
}

pub fn use_dark(ctx: &egui::Context, dark: bool) {
    DARK_MODE.store(dark, Ordering::Relaxed);
    ctx.set_theme(if dark { Theme::Dark } else { Theme::Light });
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

/// Segoe UI like the livery maker; falls back to egui's own font where it's missing.
pub fn install(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let mut semibold_chain = vec![];
    for (key, file) in [("segoe", "segoeui.ttf"), ("segoe_sb", "seguisb.ttf")] {
        if let Ok(bytes) = std::fs::read(format!("C:\\Windows\\Fonts\\{file}")) {
            fonts.font_data.insert(key.into(), Arc::new(egui::FontData::from_owned(bytes)));
            if key == "segoe" {
                fonts.families.entry(FontFamily::Proportional).or_default().insert(0, key.into());
            } else {
                semibold_chain.push(key.to_string());
            }
        }
    }
    semibold_chain.extend(fonts.families[&FontFamily::Proportional].iter().cloned());
    fonts.families.insert(FontFamily::Name("semibold".into()), semibold_chain);
    ctx.set_fonts(fonts);

    for (theme, p) in [(Theme::Dark, &DARK), (Theme::Light, &LIGHT)] {
        ctx.style_mut_of(theme, |s| {
            s.text_styles = [
                (TextStyle::Small, FontId::proportional(12.0)),
                (TextStyle::Body, FontId::proportional(14.0)),
                (TextStyle::Button, semibold(14.0)),
                (TextStyle::Heading, semibold(20.0)),
                (TextStyle::Monospace, FontId::monospace(12.5)),
            ]
            .into();
            s.spacing.item_spacing = Vec2::new(8.0, 6.0);
            s.spacing.button_padding = Vec2::new(12.0, 5.0);
            s.spacing.interact_size.y = 28.0;
            let v = &mut s.visuals;
            v.dark_mode = theme == Theme::Dark;
            v.panel_fill = p.window;
            v.window_fill = p.card;
            v.window_stroke = Stroke::new(1.0, p.border);
            v.window_corner_radius = CornerRadius::same(10);
            v.extreme_bg_color = p.input;
            v.text_edit_bg_color = Some(p.input);
            v.faint_bg_color = p.grid;
            v.code_bg_color = p.input;
            v.hyperlink_color = p.accent;
            v.warn_fg_color = p.warn;
            v.error_fg_color = p.bad;
            v.weak_text_color = Some(p.muted);
            v.selection.bg_fill = p.selection;
            v.selection.stroke = Stroke::new(1.0, p.accent);
            let w = &mut v.widgets;
            w.noninteractive.bg_fill = p.card;
            w.noninteractive.weak_bg_fill = p.card;
            w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
            w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
            for (wv, fill, stroke) in [
                (&mut w.inactive, p.input, p.border),
                (&mut w.hovered, p.input_hover, p.faint),
                (&mut w.active, p.input_hover, p.accent),
                (&mut w.open, p.input, p.border),
            ] {
                wv.bg_fill = fill;
                wv.weak_bg_fill = fill;
                wv.bg_stroke = Stroke::new(1.0, stroke);
                wv.fg_stroke = Stroke::new(1.0, p.text);
                wv.corner_radius = CornerRadius::same(7);
                wv.expansion = 0.0;
            }
        });
    }
}

/// A rounded surface that groups one step of the UI.
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal();
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(10)
        .inner_margin(16)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// "① Pick the car": an accent circle with the step number, then the title.
pub fn section(ui: &mut Ui, step: Option<u8>, title: &str) {
    let p = pal();
    ui.horizontal(|ui| {
        if let Some(n) = step {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
            ui.painter().circle_filled(rect.center(), 11.0, p.accent);
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, n.to_string(), semibold(12.0), Color32::WHITE);
            ui.add_space(2.0);
        }
        ui.label(RichText::new(title).font(semibold(16.0)).color(p.text));
    });
    ui.add_space(6.0);
}

/// Small uppercase label in front of a field ("CAR", "TEMPLATE").
pub fn caption(text: &str) -> RichText {
    RichText::new(text.to_uppercase()).font(semibold(11.0)).color(pal().muted)
}

pub fn muted(text: impl Into<String>) -> RichText {
    RichText::new(text).color(pal().muted)
}

pub fn accent_button(ui: &mut Ui, text: &str) -> Response {
    let p = pal();
    ui.add(egui::Button::new(RichText::new(text).color(Color32::WHITE)).fill(p.accent).stroke(Stroke::NONE).corner_radius(7))
}

/// The wide "Make liveries" style button.
pub fn big_accent_button(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    let p = pal();
    let fill = if enabled { p.accent } else { p.input };
    let color = if enabled { Color32::WHITE } else { p.faint };
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(text).font(semibold(16.0)).color(color))
            .fill(fill)
            .stroke(Stroke::NONE)
            .corner_radius(9)
            .min_size(Vec2::new(ui.available_width(), 42.0)),
    )
}

/// A pill switch, on = accent.
pub fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let p = pal();
    let size = Vec2::new(36.0, 20.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let r = rect.height() / 2.0;
    let fill = if *on { p.accent } else { p.input };
    let stroke = if *on { Stroke::NONE } else { Stroke::new(1.0, p.border) };
    ui.painter().rect(rect, r, fill, stroke, egui::StrokeKind::Inside);
    let x = egui::lerp((rect.left() + r)..=(rect.right() - r), t);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), r - 4.0, if *on { Color32::WHITE } else { p.muted });
    resp
}

/// Toggle switch followed by its label; clicking either flips it.
pub fn toggle_labeled(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    ui.horizontal(|ui| {
        let r = toggle(ui, on);
        let mut l = ui.add(egui::Label::new(label).sense(Sense::click()));
        if l.clicked() {
            *on = !*on;
            l.mark_changed();
        }
        r.union(l)
    })
    .inner
}

/// Joined buttons where the chosen one is filled with the accent ("Dark | Light", "New folder | Into resource").
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let p = pal();
    let mut changed = false;
    egui::Frame::new().fill(p.input).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(3).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.horizontal(|ui| {
            for (v, label) in options {
                let on = *value == *v;
                let text = RichText::new(*label).color(if on { Color32::WHITE } else { p.muted });
                let b = egui::Button::new(text).fill(if on { p.accent } else { Color32::TRANSPARENT }).stroke(Stroke::NONE).corner_radius(6);
                if ui.add(b).clicked() && !on {
                    *value = *v;
                    changed = true;
                }
            }
        });
    });
    changed
}

/// Outlined pill like "NEW", "REPLACE", "TEMPLATE".
pub fn badge(ui: &mut Ui, text: &str, color: Color32) -> Response {
    egui::Frame::new()
        .stroke(Stroke::new(1.0, color))
        .corner_radius(9)
        .inner_margin(egui::Margin::symmetric(7, 1))
        .show(ui, |ui| ui.label(RichText::new(text.to_uppercase()).font(semibold(10.5)).color(color)))
        .response
}

/// The app mark: a dark rounded tile with three racing stripes.
pub fn logo(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, size * 0.22, hex(0x1E222A));
    let s = size;
    for (i, c) in [hex(0xF0533A), hex(0xF4B04A), hex(0xFF6A51)].into_iter().enumerate() {
        let o = (i as f32 - 1.0) * s * 0.2;
        let a = egui::pos2(rect.left() + s * 0.2 + o, rect.bottom() - s * 0.15);
        let b = egui::pos2(rect.left() + s * 0.8 + o, rect.top() + s * 0.15);
        painter.line_segment([a, b], Stroke::new(s * 0.09, c));
    }
}
