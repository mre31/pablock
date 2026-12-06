//! Geist design tokens mapped onto egui.
//!
//! Scale semantics (vercel.com/geist/colors): 100 bg · 200 hover bg · 300 active bg ·
//! 400 border · 500 hover border · 600 active border · 700 high-contrast bg ·
//! 800 hover high-contrast · 900 secondary text · 1000 primary text.

use std::sync::Arc;

use egui::{
    Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Shadow, Stroke, TextStyle,
    Visuals, epaint::text::FontPriority,
};

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub dark: bool,
    pub bg100: Color32,
    pub bg200: Color32,
    pub gray100: Color32,
    pub gray200: Color32,
    pub gray300: Color32,
    pub gray400: Color32,
    pub gray500: Color32,
    pub gray600: Color32,
    pub gray700: Color32,
    pub gray900: Color32,
    pub gray1000: Color32,
    pub alpha100: Color32,
    pub alpha200: Color32,
    pub alpha400: Color32,
    pub blue100: Color32,
    pub blue300: Color32,
    pub blue700: Color32,
    pub blue900: Color32,
    pub red100: Color32,
    pub red300: Color32,
    pub red700: Color32,
    pub red800: Color32,
    pub red900: Color32,
    pub amber100: Color32,
    pub amber300: Color32,
    pub amber700: Color32,
    pub amber900: Color32,
    pub green100: Color32,
    pub green300: Color32,
    pub green700: Color32,
    pub green900: Color32,
    pub purple900: Color32,
    pub focus: Color32,
    pub overlay: Color32,
    pub selection: Color32,
}

const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub const LIGHT: Palette = Palette {
    dark: false,
    bg100: hex(0xffffff),
    bg200: hex(0xfafafa),
    gray100: hex(0xf2f2f2),
    gray200: hex(0xebebeb),
    gray300: hex(0xe6e6e6),
    gray400: hex(0xebebeb),
    gray500: hex(0xc9c9c9),
    gray600: hex(0xa8a8a8),
    gray700: hex(0x8f8f8f),
    gray900: hex(0x666666),
    gray1000: hex(0x171717),
    alpha100: Color32::from_black_alpha(13),
    alpha200: Color32::from_black_alpha(20),
    alpha400: Color32::from_black_alpha(20),
    blue100: hex(0xf0f7ff),
    blue300: hex(0xdfefff),
    blue700: hex(0x006bff),
    blue900: hex(0x005ff2),
    red100: hex(0xfff0f0),
    red300: hex(0xffe5e5),
    red700: hex(0xe5484d),
    red800: hex(0xda3036),
    red900: hex(0xca2a30),
    amber100: hex(0xfff6e5),
    amber300: hex(0xfef0cd),
    amber700: hex(0xffb224),
    amber900: hex(0xa35200),
    green100: hex(0xeffbef),
    green300: hex(0xdcf6dc),
    green700: hex(0x45a557),
    green900: hex(0x297a3a),
    purple900: hex(0x7d00cc),
    focus: hex(0x47a8ff),
    overlay: Color32::from_black_alpha(51),
    selection: hex(0xcae6ff),
};

pub const DARK: Palette = Palette {
    dark: true,
    bg100: hex(0x0a0a0a),
    bg200: hex(0x000000),
    gray100: hex(0x1a1a1a),
    gray200: hex(0x1f1f1f),
    gray300: hex(0x292929),
    gray400: hex(0x2e2e2e),
    gray500: hex(0x454545),
    gray600: hex(0x878787),
    gray700: hex(0x8f8f8f),
    gray900: hex(0xa1a1a1),
    gray1000: hex(0xededed),
    alpha100: Color32::from_rgba_premultiplied(15, 15, 15, 15),
    alpha200: Color32::from_rgba_premultiplied(23, 23, 23, 23),
    alpha400: Color32::from_rgba_premultiplied(36, 36, 36, 36),
    blue100: hex(0x0f1b2d),
    blue300: hex(0x0f2c55),
    blue700: hex(0x006efe),
    blue900: hex(0x47a8ff),
    red100: hex(0x2a1314),
    red300: hex(0x561a1e),
    red700: hex(0xe5484d),
    red800: hex(0xda3036),
    red900: hex(0xff6166),
    amber100: hex(0x291800),
    amber300: hex(0x4d2a00),
    amber700: hex(0xffb224),
    amber900: hex(0xf2a20d),
    green100: hex(0x0b2211),
    green300: hex(0x11351b),
    green700: hex(0x46a758),
    green900: hex(0x63c174),
    purple900: hex(0xbf7af0),
    focus: hex(0x47a8ff),
    overlay: Color32::from_black_alpha(153),
    selection: hex(0x0d3868),
};

pub fn palette(ctx: &egui::Context) -> &'static Palette {
    if ctx.global_style().visuals.dark_mode { &DARK } else { &LIGHT }
}

// ---------- radii (Geist materials) ----------
pub const R_SM: u8 = 6; // base / small surfaces, buttons, inputs, tooltip
pub const R_MD: u8 = 12; // medium/large surfaces, menu, modal
pub const R_FULL: u8 = 255;

// ---------- control heights (Geist buttons / inputs) ----------
pub const H_SMALL: f32 = 32.0;
pub const H_MEDIUM: f32 = 40.0;
pub const H_LARGE: f32 = 48.0;

// ---------- fonts ----------
pub const SANS_MEDIUM: &str = "geist-medium";
pub const SANS_SEMIBOLD: &str = "geist-semibold";

pub fn sans(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}
pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SANS_MEDIUM.into()))
}
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SANS_SEMIBOLD.into()))
}
pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let add = |fonts: &mut FontDefinitions, name: &str, bytes: &'static [u8]| {
        fonts.font_data.insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    };
    add(&mut fonts, "geist", include_bytes!("../../assets/fonts/Geist-Regular.ttf"));
    add(&mut fonts, "geist-medium", include_bytes!("../../assets/fonts/Geist-Medium.ttf"));
    add(&mut fonts, "geist-semibold", include_bytes!("../../assets/fonts/Geist-SemiBold.ttf"));
    add(&mut fonts, "geist-mono", include_bytes!("../../assets/fonts/GeistMono-Regular.ttf"));

    // keep egui's bundled fonts as fallbacks (emoji, symbols, non-latin)
    let fallback_prop = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let fallback_mono = fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();

    let with_fallback = |first: &str, rest: &[String]| {
        let mut v = vec![first.to_owned()];
        v.extend(rest.iter().cloned());
        v
    };
    fonts.families.insert(FontFamily::Proportional, with_fallback("geist", &fallback_prop));
    fonts.families.insert(FontFamily::Monospace, with_fallback("geist-mono", &fallback_mono));
    fonts
        .families
        .insert(FontFamily::Name(SANS_MEDIUM.into()), with_fallback("geist-medium", &fallback_prop));
    fonts
        .families
        .insert(FontFamily::Name(SANS_SEMIBOLD.into()), with_fallback("geist-semibold", &fallback_prop));
    let _ = FontPriority::Highest; // (kept for clarity: Geist is always first in each family)
    ctx.set_fonts(fonts);
}

fn visuals_for(p: &Palette) -> Visuals {
    let mut v = if p.dark { Visuals::dark() } else { Visuals::light() };
    v.dark_mode = p.dark;
    v.override_text_color = Some(p.gray1000);
    v.weak_text_color = Some(p.gray900);
    v.hyperlink_color = p.blue900;
    v.faint_bg_color = p.bg200;
    v.extreme_bg_color = p.bg100;
    v.text_edit_bg_color = Some(p.bg100);
    v.warn_fg_color = p.amber900;
    v.error_fg_color = p.red900;
    v.panel_fill = p.bg100;
    v.window_fill = p.bg100;
    v.window_stroke = Stroke::new(1.0, p.alpha400);
    v.window_corner_radius = CornerRadius::same(R_MD);
    v.menu_corner_radius = CornerRadius::same(R_MD);
    let sh = if p.dark { 120 } else { 18 };
    v.window_shadow = Shadow { offset: [0, 12], blur: 32, spread: 0, color: Color32::from_black_alpha(sh) };
    v.popup_shadow = Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(sh) };
    v.selection.bg_fill = p.selection;
    v.selection.stroke = Stroke::new(1.0, p.blue900);
    v.text_cursor.stroke = Stroke::new(1.5, p.gray1000);

    let w = &mut v.widgets;
    let r = CornerRadius::same(R_SM);
    w.noninteractive.bg_fill = p.bg100;
    w.noninteractive.weak_bg_fill = p.bg100;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.gray400);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.gray900);
    w.noninteractive.corner_radius = r;

    w.inactive.bg_fill = p.bg100;
    w.inactive.weak_bg_fill = p.bg100;
    w.inactive.bg_stroke = Stroke::new(1.0, p.alpha400);
    w.inactive.fg_stroke = Stroke::new(1.0, p.gray1000);
    w.inactive.corner_radius = r;

    w.hovered.bg_fill = p.gray100;
    w.hovered.weak_bg_fill = p.gray100;
    w.hovered.bg_stroke = Stroke::new(1.0, p.gray500);
    w.hovered.fg_stroke = Stroke::new(1.0, p.gray1000);
    w.hovered.corner_radius = r;
    w.hovered.expansion = 0.0;

    w.active.bg_fill = p.gray200;
    w.active.weak_bg_fill = p.gray200;
    w.active.bg_stroke = Stroke::new(1.0, p.gray600);
    w.active.fg_stroke = Stroke::new(1.0, p.gray1000);
    w.active.corner_radius = r;
    w.active.expansion = 0.0;

    w.open = w.active;
    v
}

pub fn apply(ctx: &egui::Context) {
    for (theme, p) in [(egui::Theme::Light, &LIGHT), (egui::Theme::Dark, &DARK)] {
        ctx.set_visuals_of(theme, visuals_for(p));
    }
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, sans(12.0)),
            (TextStyle::Body, sans(14.0)),
            (TextStyle::Button, medium(14.0)),
            (TextStyle::Monospace, mono(13.0)),
            (TextStyle::Heading, semibold(24.0)),
        ]
        .into();
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 6.0);
        style.spacing.interact_size.y = H_SMALL;
        style.spacing.scroll.bar_width = 6.0;
        style.spacing.scroll.floating = true;
        style.interaction.selectable_labels = false;
        style.url_in_tooltip = false;
    });
}
