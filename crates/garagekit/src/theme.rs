//! The "Pitlane, One Signal" look: warm graphite (or ivory) surfaces, Segoe UI, and exactly one
//! filled accent button per screen, on the next thing to do. Everything else is quiet: a selected
//! tab, chip or car is a grey fill, never a coloured one. Advanced mode swaps the coral accent for
//! violet, tightens the spacing and squares the corners, so it's clear at a glance which mode is on.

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
    /// Text and icons on an accent fill.
    pub on_accent: Color32,
    pub good: Color32,
    pub warn: Color32,
    pub bad: Color32,
    pub info: Color32,
    /// A selected tab, chip, car or row: grey, so the accent stays the one signal.
    pub selection: Color32,
    pub grid: Color32,
}

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub const DARK: Palette = Palette {
    window: hex(0x151918),
    header: hex(0x191E1B),
    card: hex(0x1D2220),
    input: hex(0x232826),
    input_hover: hex(0x2C302E),
    border: hex(0x3C453E),
    text: hex(0xF2F2EC),
    muted: hex(0xB3BDB2),
    faint: hex(0x7E887F),
    accent: hex(0xFF795D),
    on_accent: hex(0x28150D),
    good: hex(0xA9C8A5),
    warn: hex(0xF2C16D),
    bad: hex(0xFF9188),
    info: hex(0x9CC0EA),
    selection: hex(0x2C302E),
    grid: hex(0x1A1F1D),
};

pub const LIGHT: Palette = Palette {
    window: hex(0xF5F4EF),
    header: hex(0xFFFEFA),
    card: hex(0xFFFEFA),
    input: hex(0xF0EFE9),
    input_hover: hex(0xE9EAE5),
    border: hex(0xC9CEC3),
    text: hex(0x222B23),
    muted: hex(0x566252),
    faint: hex(0x8C9488),
    accent: hex(0xB93C24),
    on_accent: hex(0xFFFAF5),
    good: hex(0x3B6433),
    warn: hex(0x805000),
    bad: hex(0xAD302B),
    info: hex(0x2D5E9E),
    selection: hex(0xE9EAE5),
    grid: hex(0xF8F7F2),
};

/// Advanced mode: violet instead of coral, and a violet-tinted header.
pub const DARK_ADV: Palette = Palette { header: hex(0x1B1A24), accent: hex(0xB5A3FF), on_accent: hex(0x22183E), ..DARK };
pub const LIGHT_ADV: Palette = Palette { header: hex(0xFAF8FF), accent: hex(0x5B3FD0), on_accent: hex(0xFFFFFF), ..LIGHT };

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
                (TextStyle::Body, FontId::proportional(13.5)),
                (TextStyle::Button, FontId::proportional(13.5)),
                (TextStyle::Heading, semibold(16.0)),
                (TextStyle::Monospace, FontId::monospace(12.5)),
            ]
            .into();
            s.spacing.item_spacing = if adv { Vec2::new(6.0, 3.0) } else { Vec2::new(8.0, 6.0) };
            s.spacing.button_padding = if adv { Vec2::new(9.0, 3.0) } else { Vec2::new(11.0, 5.0) };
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
            v.selection.stroke = Stroke::new(1.0, p.text);
            let w = &mut v.widgets;
            w.noninteractive.bg_fill = p.card;
            w.noninteractive.weak_bg_fill = p.card;
            w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
            w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
            for (wv, fill, stroke) in [
                (&mut w.inactive, p.card, p.border),
                (&mut w.hovered, p.input_hover, p.faint),
                (&mut w.active, p.input_hover, p.muted),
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
    if advanced() { 3 } else { 8 }
}

/// Corners of buttons and fields.
pub fn widget_radius() -> u8 {
    if advanced() { 2 } else { 6 }
}

fn card_margin() -> i8 {
    if advanced() { 10 } else { 14 }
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

/// "① Pick the car": an accent circle with the step number, then the title.
pub fn section(ui: &mut Ui, step: Option<u8>, title: &str) {
    let p = pal();
    ui.horizontal(|ui| {
        if let Some(n) = step {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
            ui.painter().circle_stroke(rect.center(), 10.5, Stroke::new(1.5, p.accent));
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, n.to_string(), semibold(12.0), p.accent);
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
    ui.add(egui::Button::new(RichText::new(text).font(semibold(13.5)).color(p.on_accent)).fill(p.accent).stroke(Stroke::NONE).corner_radius(widget_radius()))
}

/// The wide "Make liveries" style button.
pub fn big_accent_button(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    let p = pal();
    let fill = if enabled { p.accent } else { p.input };
    let color = if enabled { p.on_accent } else { p.faint };
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(text).font(semibold(16.0)).color(color))
            .fill(fill)
            .stroke(Stroke::NONE)
            .corner_radius(widget_radius() + 2)
            .min_size(Vec2::new(ui.available_width(), if advanced() { 36.0 } else { 42.0 })),
    )
}

/// One keyboard focus target and one accessible label for the switch and its text.
pub fn toggle_labeled(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let p = pal();
    let size = Vec2::new(36.0, 20.0);
    let color = ui.visuals().text_color();
    let text = ui.painter().layout_no_wrap(label.to_owned(), egui::TextStyle::Body.resolve(ui.style()), color);
    let gap = ui.spacing().item_spacing.x;
    let full_size = Vec2::new(size.x + gap + text.size().x, size.y.max(text.size().y));
    let (full, mut resp) = ui.allocate_exact_size(full_size, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, ui.is_enabled(), *on, label));
    let rect = egui::Rect::from_center_size(full.left_center() + egui::vec2(size.x / 2.0, 0.0), size);
    if resp.has_focus() {
        ui.painter().rect_stroke(full.expand(2.0), 4.0, Stroke::new(1.5, p.accent), egui::StrokeKind::Outside);
    }
    ui.painter().galley(egui::pos2(rect.right() + gap, full.center().y - text.size().y / 2.0), text, color);
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let r = rect.height() / 2.0;
    let fill = if *on { p.accent } else { p.input };
    let stroke = if *on { Stroke::NONE } else { Stroke::new(1.0, p.border) };
    ui.painter().rect(rect, r, fill, stroke, egui::StrokeKind::Inside);
    let x = egui::lerp((rect.left() + r)..=(rect.right() - r), t);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), r - 4.0, if *on { p.on_accent } else { p.muted });
    resp
}

/// Joined buttons where the chosen one gets the grey selection fill ("New folder | Into resource").
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let p = pal();
    let mut changed = false;
    egui::Frame::new().fill(p.input).stroke(Stroke::new(1.0, p.border)).corner_radius(widget_radius() + 1).inner_margin(3).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.horizontal(|ui| {
            for (v, label) in options {
                let on = *value == *v;
                let text = if on { RichText::new(*label).font(semibold(13.5)).color(p.text) } else { RichText::new(*label).color(p.muted) };
                let b = egui::Button::new(text).fill(if on { p.input_hover } else { Color32::TRANSPARENT }).stroke(Stroke::NONE).corner_radius(widget_radius().saturating_sub(1));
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

/// The app mark: a rounded tile with three racing stripes in the current accent.
pub fn logo(ui: &mut Ui, size: f32) {
    let p = pal();
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect(rect, size * 0.22, p.input, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
    let s = size;
    for (i, c) in [p.accent, p.warn, p.accent.gamma_multiply(0.7)].into_iter().enumerate() {
        let o = (i as f32 - 1.0) * s * 0.2;
        let a = egui::pos2(rect.left() + s * 0.2 + o, rect.bottom() - s * 0.18);
        let b = egui::pos2(rect.left() + s * 0.8 + o, rect.top() + s * 0.18);
        painter.line_segment([a, b], Stroke::new(s * 0.08, c));
    }
}

/// Page tabs: the chosen one has the grey fill and a 2 px accent line under it.
pub fn tabs<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let p = pal();
    let mut changed = false;
    for (v, label) in options {
        let on = *value == *v;
        let text = if on { RichText::new(*label).font(semibold(13.5)).color(p.text) } else { RichText::new(*label).color(p.muted) };
        let b = egui::Button::new(text).fill(if on { p.selection } else { Color32::TRANSPARENT }).stroke(Stroke::NONE).corner_radius(widget_radius()).min_size(Vec2::new(0.0, 30.0));
        let r = ui.add(b);
        if on {
            let b = r.rect;
            ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(b.left() + 2.0, b.bottom() - 2.0), egui::pos2(b.right() - 2.0, b.bottom())), 0.0, p.accent);
        }
        if r.clicked() && !on {
            *value = *v;
            changed = true;
        }
    }
    changed
}

/// A filter chip: outlined and sized to its text, so big counts ("12,480 warnings") never crowd
/// the icon; the chosen one is the grey fill with bold text.
pub fn chip(ui: &mut Ui, on: bool, text: &str) -> Response {
    let p = pal();
    let label = if on { RichText::new(text).font(semibold(13.0)).color(p.text) } else { RichText::new(text).size(13.0).color(p.muted) };
    let b = egui::Button::new(label).fill(if on { p.selection } else { Color32::TRANSPARENT }).stroke(Stroke::new(1.0, p.border)).corner_radius(widget_radius()).min_size(Vec2::new(0.0, 26.0));
    ui.add(b)
}

/// A thin bar of coloured parts, e.g. the garage health (fine / warnings / errors).
pub fn stacked_bar(ui: &mut Ui, width: f32, parts: &[(f32, Color32)]) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 5.0), Sense::hover());
    let total: f32 = parts.iter().map(|(n, _)| n).sum();
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.5, pal().input_hover);
    if total > 0.0 {
        let mut x = rect.left();
        for (n, c) in parts.iter().filter(|(n, _)| *n > 0.0) {
            // Every non-empty part shows, however small.
            let w = (rect.width() * n / total).max(3.0);
            painter.rect_filled(egui::Rect::from_min_max(egui::pos2(x, rect.top()), egui::pos2((x + w).min(rect.right()), rect.bottom())), 1.5, *c);
            x += w + 2.0;
        }
    }
    resp
}

/// A small number in an outlined box, e.g. the count next to the Conflicts tab.
pub fn count_box(ui: &mut Ui, n: usize, color: Color32) -> Response {
    egui::Frame::new()
        .stroke(Stroke::new(1.0, pal().border))
        .corner_radius(4)
        .inner_margin(egui::Margin::symmetric(5, 0))
        .show(ui, |ui| ui.label(RichText::new(n.to_string()).font(semibold(11.5)).color(color)))
        .response
}

/// An outlined status in normal case, e.g. "2 warnings" next to a car's name.
pub fn pill(ui: &mut Ui, text: &str, color: Color32) -> Response {
    egui::Frame::new()
        .stroke(Stroke::new(1.0, pal().border))
        .corner_radius(widget_radius())
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| ui.label(RichText::new(text).color(color)))
        .response
}
