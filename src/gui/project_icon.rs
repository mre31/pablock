//! Project icons: decode the favicon/logo stored in the vault into a texture and
//! draw it as a Geist-style avatar (falls back to a lettered gradient tile).

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use base64::Engine;
use egui::{
    Align2, Color32, ColorImage, CornerRadius, Rect, Stroke, StrokeKind, TextureHandle,
    TextureOptions, epaint::RectShape, pos2, vec2,
};
use pablock::model::ProjectIcon;

use super::theme::{self, Palette};
use super::widgets as w;

/// Decoded icons are rasterized at this size (crisp up to ~48px at 2x).
const RASTER: u32 = 128;

pub struct IconTex {
    pub tex: TextureHandle,
    /// Covers (almost) the whole square with opaque pixels — draw full-bleed.
    pub opaque: bool,
    /// Mean luminance (0..1) of the visible pixels — picks a contrasting tile.
    pub luma: f32,
}

/// Per-session cache: project id → (content key, decoded texture or failure).
#[derive(Default)]
pub struct IconCache {
    map: HashMap<String, (u64, Option<IconTex>)>,
}

fn key(icon: &ProjectIcon) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    icon.source.hash(&mut h);
    icon.mime.hash(&mut h);
    icon.data.len().hash(&mut h);
    icon.data.get(..96).hash(&mut h);
    icon.data.get(icon.data.len().saturating_sub(96)..).hash(&mut h);
    h.finish()
}

impl IconCache {
    pub fn get(&mut self, ctx: &egui::Context, project_id: &str, icon: Option<&ProjectIcon>) -> Option<&IconTex> {
        let Some(icon) = icon else {
            self.map.remove(project_id);
            return None;
        };
        let k = key(icon);
        let stale = self.map.get(project_id).is_none_or(|(old, _)| *old != k);
        if stale {
            let tex = decode(icon).map(|(img, opaque, luma)| IconTex {
                tex: ctx.load_texture(format!("project-icon-{project_id}"), img, TextureOptions::LINEAR),
                opaque,
                luma,
            });
            self.map.insert(project_id.to_owned(), (k, tex));
        }
        self.map.get(project_id).and_then(|(_, t)| t.as_ref())
    }
}

/// Decode to RGBA, fitted into a RASTER×RASTER square (aspect kept, centered).
pub fn decode(icon: &ProjectIcon) -> Option<(ColorImage, bool, f32)> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(&icon.data).ok()?;
    let rgba: Vec<u8> = if icon.mime == "image/svg+xml" {
        let tree = resvg::usvg::Tree::from_data(&bytes, &resvg::usvg::Options::default()).ok()?;
        let size = tree.size();
        let scale = RASTER as f32 / size.width().max(size.height());
        let mut pixmap = resvg::tiny_skia::Pixmap::new(RASTER, RASTER)?;
        let dx = (RASTER as f32 - size.width() * scale) / 2.0;
        let dy = (RASTER as f32 - size.height() * scale) / 2.0;
        let t = resvg::tiny_skia::Transform::from_row(scale, 0.0, 0.0, scale, dx, dy);
        resvg::render(&tree, t, &mut pixmap.as_mut());
        // tiny-skia stores premultiplied RGBA → unpremultiply
        pixmap
            .pixels()
            .iter()
            .flat_map(|p| {
                let c = p.demultiply();
                [c.red(), c.green(), c.blue(), c.alpha()]
            })
            .collect()
    } else {
        let img = image::load_from_memory(&bytes).ok()?.to_rgba8();
        let (w0, h0) = img.dimensions();
        if w0 == 0 || h0 == 0 {
            return None;
        }
        let scale = RASTER as f32 / w0.max(h0) as f32;
        let (w1, h1) = (((w0 as f32 * scale).round() as u32).max(1), ((h0 as f32 * scale).round() as u32).max(1));
        let filter = if scale < 1.0 { image::imageops::FilterType::Lanczos3 } else { image::imageops::FilterType::CatmullRom };
        let resized = image::imageops::resize(&img, w1, h1, filter);
        let mut canvas = image::RgbaImage::new(RASTER, RASTER);
        image::imageops::overlay(&mut canvas, &resized, ((RASTER - w1) / 2) as i64, ((RASTER - h1) / 2) as i64);
        canvas.into_raw()
    };

    let mut opaque = 0usize;
    let mut luma_sum = 0f32;
    let mut weight = 0f32;
    for px in rgba.as_chunks::<4>().0 {
        let a = px[3] as f32 / 255.0;
        if px[3] > 230 {
            opaque += 1;
        }
        if a > 0.1 {
            let l = (0.2126 * px[0] as f32 + 0.7152 * px[1] as f32 + 0.0722 * px[2] as f32) / 255.0;
            luma_sum += l * a;
            weight += a;
        }
    }
    let total = (RASTER * RASTER) as usize;
    let is_opaque = opaque as f32 / total as f32 > 0.92;
    let luma = if weight > 0.0 { luma_sum / weight } else { 0.5 };
    Some((ColorImage::from_rgba_unmultiplied([RASTER as usize, RASTER as usize], &rgba), is_opaque, luma))
}

/// Draw the project avatar: its icon if available, else a lettered gradient tile.
pub fn avatar(painter: &egui::Painter, r: Rect, name: &str, icon: Option<&IconTex>, p: &Palette) {
    let radius = CornerRadius::same(((r.width() * 0.25).round() as u8).clamp(4, 10));
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    match icon {
        Some(t) if t.opaque => {
            painter.add(RectShape::filled(r, radius, Color32::WHITE).with_texture(t.tex.id(), uv));
            painter.rect_stroke(r, radius, Stroke::new(1.0, p.alpha400), StrokeKind::Inside);
        }
        Some(t) => {
            // pick a tile that keeps dark logos visible in dark mode and vice versa
            let tile = if p.dark && t.luma < 0.35 {
                Color32::from_rgb(0xed, 0xed, 0xed)
            } else if !p.dark && t.luma > 0.85 {
                p.gray1000
            } else if p.dark {
                p.gray200
            } else {
                p.bg100
            };
            painter.rect_filled(r, radius, tile);
            painter.rect_stroke(r, radius, Stroke::new(1.0, p.alpha400), StrokeKind::Inside);
            let inner = r.shrink(r.width() * 0.16);
            painter.add(RectShape::filled(inner, CornerRadius::same(2), Color32::WHITE).with_texture(t.tex.id(), uv));
        }
        None => letter_tile(painter, r, radius, name, p),
    }
}

fn letter_tile(painter: &egui::Painter, r: Rect, radius: CornerRadius, name: &str, p: &Palette) {
    let h = name.bytes().fold(5381u32, |a, b| a.wrapping_mul(33) ^ b as u32);
    let hues = [
        (p.blue700, p.purple900),
        (p.green700, p.blue700),
        (p.amber700, p.red700),
        (p.purple900, p.red700),
        (p.blue900, p.green700),
    ];
    let (a, b) = hues[(h % hues.len() as u32) as usize];
    painter.rect_filled(r, radius, a);
    // diagonal second tone, kept inside the rounded corners
    let (ne, se, sw) = (radius.ne as f32, radius.se as f32, radius.sw as f32);
    let tri = vec![
        r.right_top() + vec2(0.0, ne),
        r.right_bottom() - vec2(0.0, se),
        r.right_bottom() - vec2(se * 0.3, se * 0.3),
        r.right_bottom() - vec2(se, 0.0),
        r.left_bottom() + vec2(sw, 0.0),
    ];
    painter.add(egui::epaint::PathShape::convex_polygon(tri, w::mix(a, b, 0.7), Stroke::NONE));
    painter.rect_stroke(r, radius, Stroke::new(1.0, Color32::from_black_alpha(20)), StrokeKind::Inside);
    let initial = name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    let size = (r.height() * 0.5).max(10.0);
    painter.text(r.center(), Align2::CENTER_CENTER, initial, theme::semibold(size), Color32::WHITE);
}
