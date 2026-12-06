//! Custom window chrome: the OS decorations are turned off (winit's Wayland fallback
//! title bar looks out of place), so we draw a Geist-style title bar, window buttons,
//! a 1px window border, and handle edge/corner resizing ourselves.

use egui::{
    Align2, Color32, CornerRadius, CursorIcon, Id, LayerId, Order, Rect, ResizeDirection, Sense,
    Stroke, StrokeKind, Ui, ViewportCommand, pos2, vec2,
};

use super::theme::{self, Palette, R_SM};

/// Height of the title bar row (matches the sidebar brand row).
pub const TITLEBAR_H: f32 = 56.0;
const RESIZE_EDGE: f32 = 6.0;
const RESIZE_CORNER: f32 = 14.0;

pub fn is_maximized(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().maximized.unwrap_or(false))
}

/// Make `rect` a window-drag area (drag = move window, double-click = maximize/restore).
/// Call this BEFORE adding widgets on top of the same area so they keep their clicks.
pub fn drag_region(ui: &mut Ui, rect: Rect, salt: &str) {
    let resp = ui.interact(rect, Id::unique(("drag-region", salt)), Sense::click_and_drag());
    if resp.double_clicked() {
        let max = is_maximized(ui.ctx());
        ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!max));
    } else if resp.drag_started_by(egui::PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

/// Minimize / maximize / close, right-aligned and vertically centered in `bar`.
pub fn window_buttons(ui: &mut Ui, bar: Rect, p: &Palette) {
    let ctx = ui.ctx().clone();
    let size = vec2(32.0, 28.0);
    let gap = 4.0;
    let max = is_maximized(&ctx);
    let items: [(WinBtn, &str); 3] = [
        (WinBtn::Minimize, "Minimize"),
        (if max { WinBtn::Restore } else { WinBtn::Maximize }, if max { "Restore" } else { "Maximize" }),
        (WinBtn::Close, "Close"),
    ];
    let mut x = bar.right() - 12.0 - (size.x * 3.0 + gap * 2.0);
    for (kind, label) in items {
        let r = Rect::from_min_size(pos2(x, bar.center().y - size.y / 2.0), size);
        let resp = ui
            .interact(r, Id::unique(("winbtn", label)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let hovered = resp.hovered();
        let pressed = resp.is_pointer_button_down_on();
        let (bg, fg) = match (kind, hovered, pressed) {
            (WinBtn::Close, true, true) => (p.red800, Color32::WHITE),
            (WinBtn::Close, true, false) => (p.red700, Color32::WHITE),
            (_, true, true) => (p.alpha200, p.gray1000),
            (_, true, false) => (p.alpha100, p.gray1000),
            _ => (Color32::TRANSPARENT, p.gray900),
        };
        ui.painter().rect_filled(r, CornerRadius::same(R_SM), bg);
        paint_glyph(ui.painter(), r, kind, fg);
        if resp.clicked() {
            match kind {
                WinBtn::Minimize => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
                WinBtn::Maximize => ctx.send_viewport_cmd(ViewportCommand::Maximized(true)),
                WinBtn::Restore => ctx.send_viewport_cmd(ViewportCommand::Maximized(false)),
                WinBtn::Close => ctx.send_viewport_cmd(ViewportCommand::Close),
            }
        }
        x += size.x + gap;
    }
}

/// Total width the window buttons occupy at the right edge of a bar.
pub const BUTTONS_W: f32 = 12.0 + 32.0 * 3.0 + 4.0 * 2.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum WinBtn {
    Minimize,
    Maximize,
    Restore,
    Close,
}

fn paint_glyph(painter: &egui::Painter, r: Rect, kind: WinBtn, fg: Color32) {
    let c = r.center();
    let s = Stroke::new(1.25, fg);
    match kind {
        WinBtn::Minimize => {
            painter.line_segment([pos2(c.x - 5.0, c.y), pos2(c.x + 5.0, c.y)], s);
        }
        WinBtn::Maximize => {
            let b = Rect::from_center_size(c, vec2(10.0, 10.0));
            painter.rect_stroke(b, CornerRadius::same(2), s, StrokeKind::Middle);
        }
        WinBtn::Restore => {
            let front = Rect::from_center_size(c + vec2(-1.5, 1.5), vec2(8.0, 8.0));
            painter.rect_stroke(front, CornerRadius::same(2), s, StrokeKind::Middle);
            // back square: only the visible L-shaped part
            let (l, t, rr, b) = (front.left() + 3.0, front.top() - 3.0, front.right() + 3.0, front.bottom() - 3.0);
            painter.line_segment([pos2(l, front.top()), pos2(l, t + 1.5)], s);
            painter.line_segment([pos2(l + 1.5, t), pos2(rr - 1.5, t)], s);
            painter.line_segment([pos2(rr, t + 1.5), pos2(rr, b)], s);
            painter.line_segment([pos2(rr, b), pos2(front.right(), b)], s);
        }
        WinBtn::Close => {
            let d = 4.5;
            painter.line_segment([pos2(c.x - d, c.y - d), pos2(c.x + d, c.y + d)], s);
            painter.line_segment([pos2(c.x + d, c.y - d), pos2(c.x - d, c.y + d)], s);
        }
    }
}

/// Title bar for full-screen views (lock/setup): drag area + window buttons.
pub fn bare_title_bar(ui: &mut Ui, p: &Palette) {
    let full = ui.max_rect();
    let bar = Rect::from_min_size(full.min, vec2(full.width(), TITLEBAR_H));
    drag_region(ui, Rect::from_min_max(bar.min, pos2(bar.right() - BUTTONS_W, bar.bottom())), "bare");
    let logo = Rect::from_center_size(pos2(bar.left() + 28.0, bar.center().y), vec2(24.0, 24.0));
    super::brand::paint_logo(ui.ctx(), ui.painter(), logo, p);
    ui.painter().text(
        pos2(logo.right() + 10.0, bar.center().y),
        Align2::LEFT_CENTER,
        "pablock",
        theme::semibold(15.0),
        p.gray1000,
    );
    window_buttons(ui, bar, p);
}

/// Edge/corner resizing for the undecorated window + a hairline border.
/// Call at the END of the frame so the resize cursor wins over widget cursors.
pub fn window_frame(ctx: &egui::Context, p: &Palette) {
    if is_maximized(ctx) || ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
        return;
    }
    let r = ctx.viewport_rect();
    // hairline border on top of everything
    ctx.layer_painter(LayerId::new(Order::Foreground, Id::unique("window-border")))
        .rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.0, p.gray400), StrokeKind::Inside);

    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else { return };
    if ctx.input(|i| i.pointer.any_down() && !i.pointer.primary_pressed()) {
        return; // a drag is in progress (ours or a widget's)
    }
    let near = |d: f32, lim: f32| d >= -1.0 && d < lim;
    let (dl, dr, dt, db) = (pos.x - r.left(), r.right() - pos.x, pos.y - r.top(), r.bottom() - pos.y);
    let corner = |a: f32, b: f32| near(a, RESIZE_CORNER) && near(b, RESIZE_CORNER);
    let dir = if corner(dl, dt) {
        Some((ResizeDirection::NorthWest, CursorIcon::ResizeNorthWest))
    } else if corner(dr, dt) {
        Some((ResizeDirection::NorthEast, CursorIcon::ResizeNorthEast))
    } else if corner(dl, db) {
        Some((ResizeDirection::SouthWest, CursorIcon::ResizeSouthWest))
    } else if corner(dr, db) {
        Some((ResizeDirection::SouthEast, CursorIcon::ResizeSouthEast))
    } else if near(dl, RESIZE_EDGE) {
        Some((ResizeDirection::West, CursorIcon::ResizeWest))
    } else if near(dr, RESIZE_EDGE) {
        Some((ResizeDirection::East, CursorIcon::ResizeEast))
    } else if near(dt, RESIZE_EDGE) {
        Some((ResizeDirection::North, CursorIcon::ResizeNorth))
    } else if near(db, RESIZE_EDGE) {
        Some((ResizeDirection::South, CursorIcon::ResizeSouth))
    } else {
        None
    };
    if let Some((d, cursor)) = dir {
        ctx.set_cursor_icon(cursor);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(d));
        }
    }
}
