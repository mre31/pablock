//! Minimal stroke icons in the spirit of Geist icons (16px grid, 1.5px stroke).
//! Drawn with the painter so there are no image assets.

use egui::{Color32, Painter, Pos2, Rect, Stroke, Vec2, epaint::PathShape};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Lock,
    Plus,
    Search,
    Folder,
    Download,
    Upload,
    Trash,
    Copy,
    Eye,
    EyeOff,
    History,
    Settings,
    File,
    Git,
    Check,
    X,
    More,
    Sun,
    Moon,
    Monitor,
    Edit,
    Key,
    Warning,
}

struct Pen<'a> {
    p: &'a Painter,
    o: Pos2,
    s: f32,
    stroke: Stroke,
    color: Color32,
}

impl Pen<'_> {
    fn pt(&self, x: f32, y: f32) -> Pos2 {
        self.o + Vec2::new(x, y) * self.s
    }
    fn line(&self, pts: &[(f32, f32)]) {
        let pts: Vec<Pos2> = pts.iter().map(|&(x, y)| self.pt(x, y)).collect();
        self.p.add(PathShape::line(pts, self.stroke));
    }
    fn closed(&self, pts: &[(f32, f32)]) {
        let pts: Vec<Pos2> = pts.iter().map(|&(x, y)| self.pt(x, y)).collect();
        self.p.add(PathShape::closed_line(pts, self.stroke));
    }
    fn rect(&self, x: f32, y: f32, w: f32, h: f32, r: f32) {
        let rect = Rect::from_min_size(self.pt(x, y), Vec2::new(w, h) * self.s);
        self.p.rect_stroke(rect, r * self.s, self.stroke, egui::StrokeKind::Middle);
    }
    fn circle(&self, x: f32, y: f32, r: f32) {
        self.p.circle_stroke(self.pt(x, y), r * self.s, self.stroke);
    }
    fn dot(&self, x: f32, y: f32, r: f32) {
        self.p.circle_filled(self.pt(x, y), r * self.s, self.color);
    }
    fn arc(&self, cx: f32, cy: f32, r: f32, from_deg: f32, to_deg: f32) {
        let n = 20;
        let pts: Vec<Pos2> = (0..=n)
            .map(|i| {
                let a = (from_deg + (to_deg - from_deg) * i as f32 / n as f32).to_radians();
                self.pt(cx + r * a.cos(), cy + r * a.sin())
            })
            .collect();
        self.p.add(PathShape::line(pts, self.stroke));
    }
}

/// Paint `icon` centered in `rect` (icon box = min(rect.w, rect.h)).
pub fn paint(p: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let size = rect.width().min(rect.height());
    let s = size / 16.0;
    let o = rect.center() - Vec2::splat(size / 2.0);
    let pen = Pen { p, o, s, stroke: Stroke::new(1.5 * s.max(0.85), color), color };
    use Icon::*;
    match icon {
        Lock => {
            pen.rect(3.0, 7.0, 10.0, 7.5, 1.5);
            pen.arc(8.0, 7.0, 3.0, 180.0, 360.0);
            pen.line(&[(5.0, 7.0), (5.0, 5.0)]);
            pen.line(&[(11.0, 7.0), (11.0, 5.0)]);
            pen.line(&[(8.0, 10.0), (8.0, 11.6)]);
        }
        Plus => {
            pen.line(&[(8.0, 2.75), (8.0, 13.25)]);
            pen.line(&[(2.75, 8.0), (13.25, 8.0)]);
        }
        Search => {
            pen.circle(7.0, 7.0, 4.5);
            pen.line(&[(10.4, 10.4), (14.0, 14.0)]);
        }
        Folder => {
            pen.closed(&[(1.75, 3.0), (6.0, 3.0), (7.5, 4.75), (14.25, 4.75), (14.25, 13.25), (1.75, 13.25)]);
        }
        Download => {
            pen.line(&[(8.0, 2.0), (8.0, 10.5)]);
            pen.line(&[(4.5, 7.0), (8.0, 10.5), (11.5, 7.0)]);
            pen.line(&[(2.5, 11.0), (2.5, 13.75), (13.5, 13.75), (13.5, 11.0)]);
        }
        Upload => {
            pen.line(&[(8.0, 10.5), (8.0, 2.25)]);
            pen.line(&[(4.5, 5.75), (8.0, 2.25), (11.5, 5.75)]);
            pen.line(&[(2.5, 11.0), (2.5, 13.75), (13.5, 13.75), (13.5, 11.0)]);
        }
        Trash => {
            pen.line(&[(2.25, 4.0), (13.75, 4.0)]);
            pen.line(&[(6.0, 4.0), (6.0, 2.25), (10.0, 2.25), (10.0, 4.0)]);
            pen.line(&[(3.75, 4.0), (4.5, 14.0), (11.5, 14.0), (12.25, 4.0)]);
        }
        Copy => {
            pen.rect(5.25, 5.25, 9.0, 9.0, 1.5);
            pen.line(&[(10.75, 5.25), (10.75, 1.75), (1.75, 1.75), (1.75, 10.75), (5.25, 10.75)]);
        }
        Eye | EyeOff => {
            let n = 24;
            let top: Vec<(f32, f32)> = (0..=n)
                .map(|i| {
                    let t = i as f32 / n as f32;
                    let x = 1.25 + 13.5 * t;
                    (x, 8.0 - 5.0 * (std::f32::consts::PI * t).sin())
                })
                .collect();
            let bot: Vec<(f32, f32)> = top.iter().rev().map(|&(x, y)| (x, 16.0 - y)).collect();
            let mut all = top;
            all.extend(bot);
            pen.closed(&all);
            pen.circle(8.0, 8.0, 2.25);
            if icon == EyeOff {
                pen.line(&[(2.0, 2.0), (14.0, 14.0)]);
            }
        }
        History => {
            pen.arc(8.0, 8.0, 6.0, 200.0, 520.0);
            pen.line(&[(1.6, 3.4), (2.4, 6.0), (5.0, 5.4)]);
            pen.line(&[(8.0, 4.75), (8.0, 8.0), (10.25, 9.5)]);
        }
        Settings => {
            pen.circle(8.0, 8.0, 2.25);
            for i in 0..8 {
                let a = (i as f32 * 45.0).to_radians();
                let (c, s2) = (a.cos(), a.sin());
                pen.line(&[(8.0 + 4.6 * c, 8.0 + 4.6 * s2), (8.0 + 6.4 * c, 8.0 + 6.4 * s2)]);
            }
            pen.circle(8.0, 8.0, 4.6);
        }
        File => {
            pen.closed(&[(3.0, 1.75), (9.5, 1.75), (13.0, 5.25), (13.0, 14.25), (3.0, 14.25)]);
            pen.line(&[(9.25, 1.75), (9.25, 5.5), (13.0, 5.5)]);
        }
        Git => {
            pen.circle(4.5, 3.75, 1.75);
            pen.circle(4.5, 12.25, 1.75);
            pen.circle(11.5, 5.25, 1.75);
            pen.line(&[(4.5, 5.5), (4.5, 10.5)]);
            pen.line(&[(11.5, 7.0), (11.5, 7.75), (4.5, 10.25)]);
        }
        Check => pen.line(&[(2.75, 8.5), (6.25, 12.0), (13.25, 4.25)]),
        X => {
            pen.line(&[(3.5, 3.5), (12.5, 12.5)]);
            pen.line(&[(12.5, 3.5), (3.5, 12.5)]);
        }
        More => {
            pen.dot(3.0, 8.0, 1.15);
            pen.dot(8.0, 8.0, 1.15);
            pen.dot(13.0, 8.0, 1.15);
        }
        Sun => {
            pen.circle(8.0, 8.0, 3.0);
            for i in 0..8 {
                let a = (i as f32 * 45.0).to_radians();
                let (c, s2) = (a.cos(), a.sin());
                pen.line(&[(8.0 + 5.0 * c, 8.0 + 5.0 * s2), (8.0 + 6.5 * c, 8.0 + 6.5 * s2)]);
            }
        }
        Moon => {
            // crescent = circle(8,8,6) minus circle(11,5,5)
            pen.arc(8.0, 8.0, 6.0, 10.3, 259.7);
            pen.arc(11.0, 5.0, 5.0, 54.5, 215.5);
        }
        Monitor => {
            pen.rect(1.75, 2.5, 12.5, 8.75, 1.5);
            pen.line(&[(5.0, 14.0), (11.0, 14.0)]);
            pen.line(&[(8.0, 11.25), (8.0, 14.0)]);
        }
        Edit => {
            pen.closed(&[(10.5, 2.5), (13.5, 5.5), (5.5, 13.5), (2.5, 13.5), (2.5, 10.5)]);
            pen.line(&[(9.0, 4.0), (12.0, 7.0)]);
        }
        Key => {
            pen.circle(5.0, 11.0, 3.0);
            pen.line(&[(7.2, 8.8), (13.5, 2.5)]);
            pen.line(&[(11.0, 5.0), (13.0, 7.0)]);
            pen.line(&[(12.5, 3.5), (14.25, 5.25)]);
        }
        Warning => {
            pen.closed(&[(8.0, 1.75), (14.75, 13.75), (1.25, 13.75)]);
            pen.line(&[(8.0, 6.0), (8.0, 9.5)]);
            pen.dot(8.0, 11.6, 0.9);
        }
    }
}

pub fn small_rect(center: Pos2, size: f32) -> Rect {
    Rect::from_center_size(center, Vec2::splat(size))
}

