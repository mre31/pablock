//! Geist components drawn by hand on top of egui: Button, Input, Badge, Kbd, Toggle,
//! Note, Spinner, Tabs, Card, Checkbox, menu items.

use egui::{
    Align2, Color32, CornerRadius, CursorIcon, Frame, Id, Margin, Rect, Response, Sense, Stroke,
    StrokeKind, TextEdit, Ui, Vec2, pos2, vec2,
};

use super::icons::{self, Icon};
use super::theme::{self, Palette, H_LARGE, H_MEDIUM, H_SMALL, R_FULL, R_MD, R_SM};

// ---------------------------------------------------------------- Button

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Variant {
    /// High-contrast (gray-1000 fill). Geist "default".
    Primary,
    /// Bordered surface. Geist "secondary".
    Secondary,
    /// Transparent until hovered. Geist "tertiary".
    Tertiary,
    /// Destructive. Geist "error".
    Error,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Size {
    Small,
    Medium,
    Large,
}

impl Size {
    fn height(self) -> f32 {
        match self {
            Size::Small => H_SMALL,
            Size::Medium => H_MEDIUM,
            Size::Large => H_LARGE,
        }
    }
    fn font(self) -> f32 {
        match self {
            Size::Large => 16.0,
            _ => 14.0,
        }
    }
    fn pad(self) -> f32 {
        match self {
            Size::Small => 6.0,
            Size::Medium => 10.0,
            Size::Large => 14.0,
        }
    }
}

pub struct Button<'a> {
    text: &'a str,
    icon: Option<Icon>,
    suffix_icon: Option<Icon>,
    variant: Variant,
    size: Size,
    width: Option<f32>,
    loading: bool,
    enabled: bool,
    square: bool,
    tooltip: Option<&'a str>,
}

impl<'a> Button<'a> {
    pub fn new(text: &'a str) -> Self {
        Self {
            text,
            icon: None,
            suffix_icon: None,
            variant: Variant::Primary,
            size: Size::Small,
            width: None,
            loading: false,
            enabled: true,
            square: false,
            tooltip: None,
        }
    }
    /// Icon-only square button (Geist `svgOnly` / `shape="square"`).
    pub fn icon_only(icon: Icon) -> Self {
        let mut b = Self::new("");
        b.icon = Some(icon);
        b.square = true;
        b.variant = Variant::Tertiary;
        b
    }
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }
    pub fn variant(mut self, v: Variant) -> Self {
        self.variant = v;
        self
    }
    pub fn secondary(self) -> Self {
        self.variant(Variant::Secondary)
    }
    pub fn tertiary(self) -> Self {
        self.variant(Variant::Tertiary)
    }
    pub fn error(self) -> Self {
        self.variant(Variant::Error)
    }
    pub fn size(mut self, s: Size) -> Self {
        self.size = s;
        self
    }
    pub fn width(mut self, w: f32) -> Self {
        self.width = Some(w);
        self
    }
    pub fn full(mut self, ui: &Ui) -> Self {
        self.width = Some(ui.available_width());
        self
    }
    pub fn loading(mut self, l: bool) -> Self {
        self.loading = l;
        self
    }
    pub fn enabled(mut self, e: bool) -> Self {
        self.enabled = e;
        self
    }
    pub fn tooltip(mut self, t: &'a str) -> Self {
        self.tooltip = Some(t);
        self
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        let p = theme::palette(ui.ctx());
        let h = self.size.height();
        let font = theme::medium(self.size.font());
        let icon_sz = if self.size == Size::Large { 18.0 } else { 16.0 };
        let gap = 6.0;
        let pad = self.size.pad();

        let galley = if self.text.is_empty() {
            None
        } else {
            Some(ui.painter().layout_no_wrap(self.text.to_owned(), font, Color32::PLACEHOLDER))
        };
        let text_w = galley.as_ref().map(|g| g.size().x).unwrap_or(0.0);
        let lead_w = if self.icon.is_some() || self.loading { icon_sz } else { 0.0 };
        let trail_w = if self.suffix_icon.is_some() { icon_sz } else { 0.0 };
        let mut content_w = text_w + lead_w + trail_w;
        let n_parts = [lead_w > 0.0, text_w > 0.0, trail_w > 0.0].iter().filter(|b| **b).count();
        if n_parts > 1 {
            content_w += gap * (n_parts - 1) as f32;
        }
        let w = if self.square { h } else { self.width.unwrap_or(content_w + pad * 2.0 + 4.0) };

        let interactive = self.enabled && !self.loading;
        let sense = if interactive { Sense::click() } else { Sense::hover() };
        let (rect, mut resp) = ui.allocate_exact_size(vec2(w, h), sense);

        if ui.is_rect_visible(rect) {
            let hovered = resp.hovered() && interactive;
            let pressed = resp.is_pointer_button_down_on() && interactive;
            let (fill, fg, stroke) = colors(p, self.variant, hovered, pressed, self.enabled);
            let painter = ui.painter();
            painter.rect_filled(rect, CornerRadius::same(R_SM), fill);
            if let Some(s) = stroke {
                painter.rect_stroke(rect, CornerRadius::same(R_SM), Stroke::new(1.0, s), StrokeKind::Inside);
            }
            if resp.has_focus() {
                focus_ring(painter, rect, R_SM, p);
            }
            let mut x = rect.center().x - content_w / 2.0;
            if self.loading {
                spinner_at(ui, icons::small_rect(pos2(x + icon_sz / 2.0, rect.center().y), icon_sz - 2.0), fg);
                x += icon_sz + gap;
            } else if let Some(ic) = self.icon {
                icons::paint(painter, icons::small_rect(pos2(x + icon_sz / 2.0, rect.center().y), icon_sz), ic, fg);
                x += icon_sz + gap;
            }
            if let Some(g) = galley {
                let y = rect.center().y - g.size().y / 2.0;
                painter.galley(pos2(x, y), g, fg);
                x += text_w + gap;
            }
            if let Some(ic) = self.suffix_icon {
                icons::paint(painter, icons::small_rect(pos2(x + icon_sz / 2.0, rect.center().y), icon_sz), ic, fg);
            }
        }
        if interactive {
            resp = resp.on_hover_cursor(CursorIcon::PointingHand);
        }
        if let Some(t) = self.tooltip {
            resp = resp.on_hover_text(t);
        }
        resp
    }
}

fn colors(p: &Palette, v: Variant, hovered: bool, pressed: bool, enabled: bool) -> (Color32, Color32, Option<Color32>) {
    if !enabled {
        return (p.gray100, p.gray700, Some(p.gray400));
    }
    match v {
        Variant::Primary => {
            let fill = if pressed {
                mix(p.gray1000, p.bg100, 0.25)
            } else if hovered {
                mix(p.gray1000, p.bg100, 0.16)
            } else {
                p.gray1000
            };
            (fill, p.bg100, None)
        }
        Variant::Secondary => {
            let fill = if pressed { p.gray200 } else if hovered { p.gray100 } else { p.bg100 };
            (fill, p.gray1000, Some(p.alpha400))
        }
        Variant::Tertiary => {
            let fill = if pressed { p.alpha200 } else if hovered { p.alpha100 } else { Color32::TRANSPARENT };
            (fill, if hovered { p.gray1000 } else { p.gray900 }, None)
        }
        Variant::Error => {
            let fill = if pressed { p.red900 } else if hovered { p.red800 } else { p.red700 };
            (fill, Color32::WHITE, None)
        }
    }
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

pub fn focus_ring(painter: &egui::Painter, rect: Rect, r: u8, p: &Palette) {
    painter.rect_stroke(rect.expand(2.0), CornerRadius::same(r.saturating_add(2)), Stroke::new(2.0, p.focus), StrokeKind::Outside);
}

// ---------------------------------------------------------------- Input

pub struct Input<'a> {
    text: &'a mut String,
    id: Id,
    hint: &'a str,
    password: bool,
    mono: bool,
    size: Size,
    width: Option<f32>,
    prefix: Option<Icon>,
    error: bool,
    autofocus: bool,
    enabled: bool,
}

pub struct InputResponse {
    pub response: Response,
    pub submitted: bool,
}

impl<'a> Input<'a> {
    pub fn new(id: impl std::hash::Hash + std::fmt::Debug, text: &'a mut String) -> Self {
        Self {
            text,
            id: Id::unique(id),
            hint: "",
            password: false,
            mono: false,
            size: Size::Small,
            width: None,
            prefix: None,
            error: false,
            autofocus: false,
            enabled: true,
        }
    }
    pub fn hint(mut self, h: &'a str) -> Self {
        self.hint = h;
        self
    }
    pub fn password(mut self, p: bool) -> Self {
        self.password = p;
        self
    }
    pub fn mono(mut self) -> Self {
        self.mono = true;
        self
    }
    pub fn size(mut self, s: Size) -> Self {
        self.size = s;
        self
    }
    pub fn width(mut self, w: f32) -> Self {
        self.width = Some(w);
        self
    }
    pub fn prefix(mut self, i: Icon) -> Self {
        self.prefix = Some(i);
        self
    }
    pub fn error(mut self, e: bool) -> Self {
        self.error = e;
        self
    }
    pub fn autofocus(mut self, a: bool) -> Self {
        self.autofocus = a;
        self
    }
    pub fn enabled(mut self, e: bool) -> Self {
        self.enabled = e;
        self
    }

    pub fn show(self, ui: &mut Ui) -> InputResponse {
        let p = theme::palette(ui.ctx());
        let h = self.size.height();
        let w = self.width.unwrap_or_else(|| ui.available_width());
        let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
        let focused = ui.memory(|m| m.has_focus(self.id));
        let hovered = ui.rect_contains_pointer(rect);

        let border = if self.error {
            p.red700
        } else if focused {
            p.gray600
        } else if hovered {
            p.gray500
        } else {
            p.alpha400
        };
        let fill = if self.enabled { p.bg100 } else { p.gray100 };
        let painter = ui.painter().clone();
        painter.rect_filled(rect, CornerRadius::same(R_SM), fill);
        painter.rect_stroke(rect, CornerRadius::same(R_SM), Stroke::new(1.0, border), StrokeKind::Inside);
        if focused {
            let ring = if self.error { p.red300 } else { p.alpha200 };
            painter.rect_stroke(rect.expand(1.0), CornerRadius::same(R_SM + 1), Stroke::new(3.0, ring), StrokeKind::Outside);
        }

        let mut inner = rect.shrink2(vec2(12.0, 0.0));
        if let Some(ic) = self.prefix {
            icons::paint(&painter, icons::small_rect(pos2(inner.left() + 8.0, rect.center().y), 16.0), ic, p.gray900);
            inner.min.x += 26.0;
        }
        let font = if self.mono { theme::mono(13.0) } else { theme::sans(if self.size == Size::Large { 16.0 } else { 14.0 }) };
        let te = TextEdit::singleline(self.text)
            .id(self.id)
            .hint_text(egui::RichText::new(self.hint).color(p.gray700).font(font.clone()))
            .password(self.password)
            .font(font)
            .text_color(p.gray1000)
            .frame(Frame::NONE)
            .margin(Margin::ZERO)
            .align(Align2::LEFT_CENTER)
            .min_size(vec2(inner.width(), h))
            .desired_width(inner.width())
            .interactive(self.enabled);
        let response = ui.put(Rect::from_min_size(inner.min, vec2(inner.width(), h)), te);
        if self.autofocus && !focused && ui.memory(|m| m.focused().is_none()) {
            response.request_focus();
        }
        let submitted = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        InputResponse { response, submitted }
    }
}

// ---------------------------------------------------------------- Badge

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Gray,
    Blue,
    Green,
    Amber,
    Red,
}

pub fn tone_colors(p: &Palette, t: Tone) -> (Color32, Color32) {
    match t {
        Tone::Gray => (p.gray100, p.gray1000),
        Tone::Blue => (p.blue100, p.blue900),
        Tone::Green => (p.green100, p.green900),
        Tone::Amber => (p.amber100, p.amber900),
        Tone::Red => (p.red100, p.red900),
    }
}

/// Geist Badge (small: 20px, pill).
pub fn badge(ui: &mut Ui, text: &str, tone: Tone) -> Response {
    badge_icon(ui, None, text, tone)
}

pub fn badge_icon(ui: &mut Ui, icon: Option<Icon>, text: &str, tone: Tone) -> Response {
    let p = theme::palette(ui.ctx());
    let (bg, fg) = tone_colors(p, tone);
    let g = ui.painter().layout_no_wrap(text.to_owned(), theme::medium(11.0), fg);
    let icon_w = if icon.is_some() { 14.0 } else { 0.0 };
    let w = g.size().x + 14.0 + icon_w;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(R_FULL), bg);
    let mut x = rect.left() + 7.0;
    if let Some(ic) = icon {
        icons::paint(ui.painter(), icons::small_rect(pos2(x + 5.5, rect.center().y), 11.0), ic, fg);
        x += icon_w;
    }
    ui.painter().galley(pos2(x, rect.center().y - g.size().y / 2.0), g, fg);
    resp
}




// ---------------------------------------------------------------- Misc

pub fn spinner_at(ui: &Ui, rect: Rect, color: Color32) {
    let t = ui.input(|i| i.time) as f32;
    let c = rect.center();
    let r = rect.width() / 2.0 - 1.0;
    for i in 0..12 {
        let a = (i as f32 / 12.0) * std::f32::consts::TAU;
        let phase = ((t * 1.2 - i as f32 / 12.0).rem_euclid(1.0) * 255.0) as u8;
        let alpha = 255u8.saturating_sub(phase).max(40);
        let col = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha);
        let d = Vec2::angled(a);
        ui.painter().line_segment([c + d * (r * 0.5), c + d * r], Stroke::new(1.6, col));
    }
    ui.ctx().request_repaint();
}


/// Geist Toggle (switch).
pub fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let p = theme::palette(ui.ctx());
    let (rect, mut resp) = ui.allocate_exact_size(vec2(28.0, 16.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool(resp.id, *on);
    let bg = mix(p.gray300, p.blue700, t);
    ui.painter().rect_filled(rect, CornerRadius::same(R_FULL), bg);
    let x = egui::lerp(rect.left() + 8.0..=rect.right() - 8.0, t);
    ui.painter().circle_filled(pos2(x, rect.center().y), 6.0, Color32::WHITE);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Geist Checkbox with label.
pub fn checkbox(ui: &mut Ui, checked: &mut bool, label: &str) -> Response {
    let p = theme::palette(ui.ctx());
    let g = ui.painter().layout_no_wrap(label.to_owned(), theme::sans(14.0), p.gray1000);
    let (rect, mut resp) = ui.allocate_exact_size(vec2(16.0 + 8.0 + g.size().x, 20.0), Sense::click());
    if resp.clicked() {
        *checked = !*checked;
        resp.mark_changed();
    }
    let b = Rect::from_center_size(pos2(rect.left() + 8.0, rect.center().y), Vec2::splat(16.0));
    if *checked {
        ui.painter().rect_filled(b, CornerRadius::same(4), p.gray1000);
        icons::paint(ui.painter(), b.shrink(2.0), Icon::Check, p.bg100);
    } else {
        let border = if resp.hovered() { p.gray600 } else { p.gray500 };
        ui.painter().rect_filled(b, CornerRadius::same(4), p.bg100);
        ui.painter().rect_stroke(b, CornerRadius::same(4), Stroke::new(1.0, border), StrokeKind::Inside);
    }
    ui.painter().galley(pos2(b.right() + 8.0, rect.center().y - g.size().y / 2.0), g, p.gray1000);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Segmented "Switch" control (Geist Switch). Returns true if changed.
pub fn segmented(ui: &mut Ui, id: &str, options: &[(&str, Option<Icon>)], selected: &mut usize) -> bool {
    let p = theme::palette(ui.ctx());
    let font = theme::medium(13.0);
    let widths: Vec<f32> = options
        .iter()
        .map(|(t, ic)| {
            let tw = if t.is_empty() { 0.0 } else { ui.painter().layout_no_wrap(t.to_string(), font.clone(), p.gray1000).size().x };
            tw + if ic.is_some() { 16.0 + if t.is_empty() { 0.0 } else { 6.0 } } else { 0.0 } + 20.0
        })
        .collect();
    let total: f32 = widths.iter().sum::<f32>() + 8.0;
    let (rect, _) = ui.allocate_exact_size(vec2(total, H_SMALL), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect_filled(rect, CornerRadius::same(R_SM), p.gray100);
    painter.rect_stroke(rect, CornerRadius::same(R_SM), Stroke::new(1.0, p.alpha400), StrokeKind::Inside);
    let mut x = rect.left() + 4.0;
    let mut changed = false;
    for (i, ((text, ic), w)) in options.iter().zip(widths).enumerate() {
        let r = Rect::from_min_size(pos2(x, rect.top() + 4.0), vec2(w, rect.height() - 8.0));
        let resp = ui.interact(r, Id::unique((id, i)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        if resp.clicked() && *selected != i {
            *selected = i;
            changed = true;
        }
        let active = *selected == i;
        if active {
            painter.rect_filled(r, CornerRadius::same(4), p.bg100);
            painter.rect_stroke(r, CornerRadius::same(4), Stroke::new(1.0, p.alpha400), StrokeKind::Inside);
        }
        let fg = if active || resp.hovered() { p.gray1000 } else { p.gray900 };
        let g = if text.is_empty() { None } else { Some(painter.layout_no_wrap(text.to_string(), font.clone(), fg)) };
        let cw = g.as_ref().map(|g| g.size().x).unwrap_or(0.0) + if ic.is_some() { 16.0 + if g.is_some() { 6.0 } else { 0.0 } } else { 0.0 };
        let mut cx = r.center().x - cw / 2.0;
        if let Some(ic) = ic {
            icons::paint(&painter, icons::small_rect(pos2(cx + 8.0, r.center().y), 14.0), *ic, fg);
            cx += 22.0;
        }
        if let Some(g) = g {
            painter.galley(pos2(cx, r.center().y - g.size().y / 2.0), g, fg);
        }
        x += w;
    }
    changed
}

/// Geist Tabs (underline style). Returns true if changed.
pub fn tabs(ui: &mut Ui, id: &str, labels: &[&str], selected: &mut usize) -> bool {
    let p = theme::palette(ui.ctx());
    let mut changed = false;
    let full = ui.available_width();
    let (row, _) = ui.allocate_exact_size(vec2(full, 40.0), Sense::hover());
    ui.painter().line_segment([row.left_bottom() - vec2(0.0, 0.5), row.right_bottom() - vec2(0.0, 0.5)], Stroke::new(1.0, p.gray400));
    let mut x = row.left();
    for (i, label) in labels.iter().enumerate() {
        let g = ui.painter().layout_no_wrap(label.to_string(), theme::sans(14.0), p.gray1000);
        let w = g.size().x + 24.0;
        let r = Rect::from_min_size(pos2(x, row.top()), vec2(w, row.height()));
        let resp = ui.interact(r, Id::unique((id, i)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        if resp.clicked() && *selected != i {
            *selected = i;
            changed = true;
        }
        let active = *selected == i;
        let fg = if active || resp.hovered() { p.gray1000 } else { p.gray900 };
        if resp.hovered() && !active {
            ui.painter().rect_filled(r.shrink2(vec2(2.0, 6.0)), CornerRadius::same(R_SM), p.alpha100);
        }
        let g = ui.painter().layout_no_wrap(label.to_string(), theme::sans(14.0), fg);
        ui.painter().galley(r.center() - g.size() / 2.0, g, fg);
        if active {
            let y = row.bottom() - 1.0;
            ui.painter().line_segment([pos2(r.left() + 12.0, y), pos2(r.right() - 12.0, y)], Stroke::new(2.0, p.gray1000));
        }
        x += w;
    }
    changed
}

/// Geist Note (inline message box).
pub fn note(ui: &mut Ui, tone: Tone, icon: Icon, text: &str) {
    let p = theme::palette(ui.ctx());
    let (bg, fg) = tone_colors(p, tone);
    let border = match tone {
        Tone::Red => p.red300,
        Tone::Amber => p.amber300,
        Tone::Blue => p.blue300,
        Tone::Green => p.green300,
        _ => p.gray400,
    };
    Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(CornerRadius::same(R_SM))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(16.0, 18.0), Sense::hover());
                icons::paint(ui.painter(), r, icon, fg);
                ui.add(egui::Label::new(egui::RichText::new(text).color(fg).font(theme::sans(13.0))).wrap());
            });
        });
}

/// Surface card (material-base).
pub fn card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let p = theme::palette(ui.ctx());
    Frame::new()
        .fill(p.bg100)
        .stroke(Stroke::new(1.0, p.gray400))
        .corner_radius(CornerRadius::same(R_MD))
        .inner_margin(Margin::same(20))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        });
}

/// Label helpers
pub fn text(ui: &mut Ui, s: &str, font: egui::FontId, color: Color32) -> Response {
    ui.add(egui::Label::new(egui::RichText::new(s).font(font).color(color)).selectable(false))
}
pub fn text_trunc(ui: &mut Ui, s: &str, font: egui::FontId, color: Color32) -> Response {
    ui.add(egui::Label::new(egui::RichText::new(s).font(font).color(color)).truncate().selectable(false))
}

/// A clickable row (sidebar item / list row). Returns response; caller paints content inside rect.
pub fn row(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, h: f32, selected: bool) -> (Rect, Response) {
    let p = theme::palette(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let resp = ui.interact(rect, Id::unique(id), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    let fill = if selected {
        p.alpha200
    } else if resp.hovered() {
        p.alpha100
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(R_SM), fill);
    (rect, resp)
}

/// Menu item inside a popup menu.
pub fn menu_item(ui: &mut Ui, icon: Icon, label: &str, danger: bool) -> Response {
    let p = theme::palette(ui.ctx());
    let (rect, resp) = row(ui, ("menu", label), 36.0, false);
    let fg = if danger { p.red900 } else { p.gray1000 };
    icons::paint(ui.painter(), icons::small_rect(pos2(rect.left() + 18.0, rect.center().y), 16.0), icon, fg);
    ui.painter().text(pos2(rect.left() + 36.0, rect.center().y), Align2::LEFT_CENTER, label, theme::sans(14.0), fg);
    resp
}

pub fn separator(ui: &mut Ui) {
    let p = theme::palette(ui.ctx());
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().line_segment([r.left_center(), r.right_center()], Stroke::new(1.0, p.gray400));
}
