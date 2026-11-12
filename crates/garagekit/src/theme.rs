//! The YFT Livery Maker look: its palette, Segoe UI, rounded cards, numbered steps, accent
//! buttons, switches and segmented controls. Advanced mode swaps the orange accent for violet,
//! tightens the spacing and squares the corners, so it's clear at a glance which mode is on.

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

/// Advanced mode: violet instead of orange, and a violet-tinted header.
pub const DARK_ADV: Palette = Palette { header: hex(0x100E1A), accent: hex(0x8B7CF6), selection: hex(0x2A2546), ..DARK };
pub const LIGHT_ADV: Palette = Palette { header: hex(0xFAF8FF), accent: hex(0x6D4AE0), selection: hex(0xECE7FF), ..LIGHT };

static DARK_MODE: AtomicBool = AtomicBool::new(true);
static ADVANCED: AtomicBool = AtomicBool::new(false);

fn palette(dark: bool, advanced: bool) -> &'static Palette {
    match (dark, advanced) {
        (true, false) => &DARK,
        (false, false) => &LIGHT,
        (true, true) => &DARK_ADV,
        (false, true) => &LIGHT_ADV,
    }
}

/// The palette in use (set by [`use_dark`] and [`use_advanced`]).
pub fn pal() -> &'static Palette {
    palette(DARK_MODE.load(Ordering::Relaxed), advanced())
}

/// Whether Advanced mode is on (set by [`use_advanced`]).
pub fn advanced() -> bool {
    ADVANCED.load(Ordering::Relaxed)
}

/// Switches the accent, spacing and corners between Simple and Advanced.
pub fn use_advanced(ctx: &egui::Context, on: bool) {
    ADVANCED.store(on, Ordering::Relaxed);
    apply_style(ctx);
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
    // Material Symbols last in every family, so an icon character works inside any label.
    let icons = egui_material_icons::font_insert();
    fonts.font_data.insert(icons.name.clone(), Arc::new(icons.data));
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        fonts.families.entry(family).or_default().push(icons.name.clone());
    }
    fonts.families.insert(FontFamily::Name(egui_material_icons::FONT_FAMILY.into()), vec![icons.name.clone()]);
    semibold_chain.extend(fonts.families[&FontFamily::Proportional].iter().cloned());
    fonts.families.insert(FontFamily::Name("semibold".into()), semibold_chain);
    ctx.set_fonts(fonts);
    apply_style(ctx);
}

/// Colours, spacing and corners for both themes in the current mode.
fn apply_style(ctx: &egui::Context) {
    let adv = advanced();
    for theme in [Theme::Dark, Theme::Light] {
        let p = palette(theme == Theme::Dark, adv);
        ctx.style_mut_of(theme, |s| {
            s.text_styles = [
                (TextStyle::Small, FontId::proportional(12.0)),
                (TextStyle::Body, FontId::proportional(14.0)),
                (TextStyle::Button, semibold(14.0)),
                (TextStyle::Heading, semibold(20.0)),
                (TextStyle::Monospace, FontId::monospace(12.5)),
            ]
            .into();
            s.spacing.item_spacing = if adv { Vec2::new(6.0, 3.0) } else { Vec2::new(8.0, 6.0) };
            s.spacing.button_padding = if adv { Vec2::new(10.0, 3.0) } else { Vec2::new(12.0, 5.0) };
            s.spacing.interact_size.y = if adv { 24.0 } else { 28.0 };
            let v = &mut s.visuals;
            v.dark_mode = theme == Theme::Dark;
            v.panel_fill = p.window;
            v.window_fill = p.card;
            v.window_stroke = Stroke::new(1.0, p.border);
            v.window_corner_radius = CornerRadius::same(card_radius());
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
                wv.corner_radius = CornerRadius::same(widget_radius());
                wv.expansion = 0.0;
            }
        });
    }
}

/// Corners of cards and tiles: round in Simple mode, squarer in Advanced.
pub fn card_radius() -> u8 {
    if advanced() { 5 } else { 10 }
}

/// Corners of buttons and fields.
pub fn widget_radius() -> u8 {
    if advanced() { 4 } else { 7 }
}

fn card_margin() -> i8 {
    if advanced() { 12 } else { 16 }
}

/// A rounded surface that groups one step of the UI.
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal();
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(card_radius())
        .inner_margin(card_margin())
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// A card that only exists in Advanced mode: accent outline and an "ADVANCED" caption, so it's
/// clear which details are the extra ones.
pub fn adv_card<R>(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal();
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.accent))
        .corner_radius(card_radius())
        .inner_margin(card_margin())
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{} ADVANCED", crate::icons::ADVANCED)).font(semibold(10.5)).color(p.accent));
                if !title.is_empty() {
                    ui.label(RichText::new(title).font(semibold(14.0)).color(p.text));
                }
            });
            ui.add_space(4.0);
            add(ui)
        })
        .inner
}

/// IDs, file names, hashes and paths: monospace in Advanced, normal text in Simple.
pub fn tech(text: impl Into<String>) -> RichText {
    let t = RichText::new(text);
    if advanced() { t.monospace() } else { t }
}

/// A frameless icon button with a hover text (the icon alone says too little).
pub fn icon_button(ui: &mut Ui, icon: &str, hover: &str) -> Response {
    ui.add(egui::Button::new(RichText::new(icon).size(18.0).color(pal().muted)).frame(false)).on_hover_text(hover)
}

/// A small filled count bubble, e.g. the number of conflicts next to a tab.
pub fn count_bubble(ui: &mut Ui, n: usize, color: Color32) -> Response {
    egui::Frame::new()
        .fill(color)
        .corner_radius(9)
        .inner_margin(egui::Margin::symmetric(6, 0))
        .show(ui, |ui| ui.label(RichText::new(n.to_string()).font(semibold(11.0)).color(Color32::WHITE)))
        .response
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
    ui.add(egui::Button::new(RichText::new(text).color(Color32::WHITE)).fill(p.accent).stroke(Stroke::NONE).corner_radius(widget_radius()))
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
            .corner_radius(widget_radius() + 2)
            .min_size(Vec2::new(ui.available_width(), if advanced() { 36.0 } else { 42.0 })),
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
    egui::Frame::new().fill(p.input).stroke(Stroke::new(1.0, p.border)).corner_radius(widget_radius() + 1).inner_margin(3).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.horizontal(|ui| {
            for (v, label) in options {
                let on = *value == *v;
                let text = RichText::new(*label).color(if on { Color32::WHITE } else { p.muted });
                let b = egui::Button::new(text).fill(if on { p.accent } else { Color32::TRANSPARENT }).stroke(Stroke::NONE).corner_radius(widget_radius().saturating_sub(1));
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
