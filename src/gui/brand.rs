//! The pablock logo (isometric cube with a "P"), from `assets/logo.png`.
//! Light theme uses it as drawn (black cube, light seams); dark theme uses an
//! inverted copy (white cube, dark seams) so it reads like a monochrome mark.

use std::sync::Arc;

use egui::{Color32, ColorImage, CornerRadius, Id, Rect, TextureHandle, TextureOptions, epaint::RectShape, pos2};

use super::theme::Palette;

const LOGO_PNG: &[u8] = include_bytes!("../../assets/logo.png");
/// App icon: white cube on a black tile, so it stays visible on dark docks.
const APP_ICON_PNG: &[u8] = include_bytes!("../../packaging/pablock.png");

fn decode() -> Option<image::RgbaImage> {
    Some(image::load_from_memory(LOGO_PNG).ok()?.to_rgba8())
}

fn texture(ctx: &egui::Context, dark: bool) -> Option<TextureHandle> {
    let id = Id::unique(("pablock-logo", dark));
    if let Some(t) = ctx.data(|d| d.get_temp::<Arc<TextureHandle>>(id)) {
        return Some((*t).clone());
    }
    let mut img = decode()?;
    if dark {
        for px in img.pixels_mut() {
            px.0 = [255 - px.0[0], 255 - px.0[1], 255 - px.0[2], px.0[3]];
        }
    }
    let (w, h) = img.dimensions();
    let ci = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.as_raw());
    let tex = ctx.load_texture(if dark { "logo-dark" } else { "logo-light" }, ci, TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, Arc::new(tex.clone())));
    Some(tex)
}

/// Paint the logo fitted into `rect`.
pub fn paint_logo(ctx: &egui::Context, painter: &egui::Painter, rect: Rect, p: &Palette) {
    if let Some(t) = texture(ctx, p.dark) {
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        painter.add(RectShape::filled(rect, CornerRadius::ZERO, Color32::WHITE).with_texture(t.id(), uv));
    }
}

/// Window icon for X11 / Windows / macOS (Wayland takes it from the .desktop file).
pub fn window_icon() -> Option<egui::IconData> {
    let img = image::load_from_memory(APP_ICON_PNG).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData { rgba: img.into_raw(), width, height })
}
