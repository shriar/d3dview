//! Crisp geometric vector icons painted directly on egui's painter (zero external asset
//! bloat, sharp at 100–200% scaling, inherits exact theme foreground colour).

use eframe::egui::{self, Color32, Pos2, Rect, Response, Sense, Stroke, Vec2, pos2, vec2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Open,
    Fit,
    ZoomBox,
    ZoomTo,
    Layers,
    Inspector,
    Plot,
    Back,
    Forward,
    ThemeDark,
    ThemeLight,
    ThemeSystem,
    Help,
    Close,
    Grid,
    Warning,
    Error,
    Info,
}

pub fn paint_icon(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let s = rect.width().min(rect.height()) * 0.5;
    let stroke = Stroke::new(1.5, color);
    let thin = Stroke::new(1.2, color);

    match icon {
        Icon::Open => {
            // Simple folder silhouette
            let pts = [
                pos2(c.x - s * 0.85, c.y - s * 0.55),
                pos2(c.x - s * 0.25, c.y - s * 0.55),
                pos2(c.x - s * 0.05, c.y - s * 0.30),
                pos2(c.x + s * 0.85, c.y - s * 0.30),
                pos2(c.x + s * 0.85, c.y + s * 0.60),
                pos2(c.x - s * 0.85, c.y + s * 0.60),
            ];
            painter.add(egui::Shape::closed_line(pts.to_vec(), stroke));
        }
        Icon::Fit => {
            // Four corner brackets
            let r = s * 0.78;
            let k = s * 0.34;
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                let corner = pos2(c.x + sx * r, c.y + sy * r);
                painter.line_segment([corner, pos2(corner.x - sx * k, corner.y)], stroke);
                painter.line_segment([corner, pos2(corner.x, corner.y - sy * k)], stroke);
            }
        }
        Icon::ZoomBox => {
            let b = Rect::from_center_size(c, vec2(s * 1.45, s * 1.25));
            painter.rect_stroke(b, 1.0, stroke, egui::StrokeKind::Inside);
            let p1 = pos2(b.right() - s * 0.2, b.bottom() - s * 0.2);
            let p2 = pos2(b.right() + s * 0.15, b.bottom() + s * 0.15);
            painter.line_segment([p1, p2], stroke);
        }
        Icon::ZoomTo => {
            // Magnifier over a small corner-bracket extent
            let cc = pos2(c.x - s * 0.12, c.y - s * 0.12);
            painter.circle_stroke(cc, s * 0.48, stroke);
            painter.line_segment(
                [
                    pos2(cc.x + s * 0.34, cc.y + s * 0.34),
                    pos2(c.x + s * 0.78, c.y + s * 0.78),
                ],
                stroke,
            );
        }
        Icon::Layers => {
            // Stacked diamonds
            for dy in [-s * 0.38, 0.0, s * 0.38] {
                let pts = [
                    pos2(c.x, c.y + dy - s * 0.22),
                    pos2(c.x + s * 0.78, c.y + dy),
                    pos2(c.x, c.y + dy + s * 0.22),
                    pos2(c.x - s * 0.78, c.y + dy),
                ];
                painter.add(egui::Shape::closed_line(pts.to_vec(), thin));
            }
        }
        Icon::Inspector => {
            // Three horizontal sliders
            for (i, kx) in [-0.25, 0.35, -0.05].iter().enumerate() {
                let y = c.y + (i as f32 - 1.0) * s * 0.52;
                painter.line_segment([pos2(c.x - s * 0.8, y), pos2(c.x + s * 0.8, y)], thin);
                painter.circle_filled(pos2(c.x + s * kx, y), s * 0.20, color);
            }
        }
        Icon::Plot => {
            // Line chart: L-shaped axes + polyline with markers
            painter.line_segment(
                [
                    pos2(c.x - s * 0.78, c.y - s * 0.72),
                    pos2(c.x - s * 0.78, c.y + s * 0.72),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    pos2(c.x - s * 0.78, c.y + s * 0.72),
                    pos2(c.x + s * 0.82, c.y + s * 0.72),
                ],
                stroke,
            );
            let pts = [
                pos2(c.x - s * 0.50, c.y + s * 0.34),
                pos2(c.x - s * 0.14, c.y - s * 0.10),
                pos2(c.x + s * 0.22, c.y + s * 0.12),
                pos2(c.x + s * 0.68, c.y - s * 0.48),
            ];
            painter.add(egui::Shape::line(pts.to_vec(), thin));
            for p in pts {
                painter.circle_filled(p, s * 0.14, color);
            }
        }
        Icon::Back => {
            let pts = [
                pos2(c.x + s * 0.2, c.y - s * 0.55),
                pos2(c.x - s * 0.45, c.y),
                pos2(c.x + s * 0.2, c.y + s * 0.55),
            ];
            painter.add(egui::Shape::line(pts.to_vec(), stroke));
            painter.line_segment(
                [pos2(c.x - s * 0.4, c.y), pos2(c.x + s * 0.65, c.y)],
                stroke,
            );
        }
        Icon::Forward => {
            let pts = [
                pos2(c.x - s * 0.2, c.y - s * 0.55),
                pos2(c.x + s * 0.45, c.y),
                pos2(c.x - s * 0.2, c.y + s * 0.55),
            ];
            painter.add(egui::Shape::line(pts.to_vec(), stroke));
            painter.line_segment(
                [pos2(c.x + s * 0.4, c.y), pos2(c.x - s * 0.65, c.y)],
                stroke,
            );
        }
        Icon::ThemeDark => {
            painter.circle_stroke(c, s * 0.62, stroke);
            painter.circle_filled(
                pos2(c.x + s * 0.24, c.y - s * 0.14),
                s * 0.42,
                Color32::TRANSPARENT,
            );
            painter.line_segment([pos2(c.x, c.y - s * 0.62), pos2(c.x, c.y + s * 0.62)], thin);
        }
        Icon::ThemeLight => {
            painter.circle_stroke(c, s * 0.36, stroke);
            for i in 0..8 {
                let ang = (i as f32) * std::f32::consts::FRAC_PI_4;
                let dir = vec2(ang.cos(), ang.sin());
                painter.line_segment([c + dir * (s * 0.56), c + dir * (s * 0.85)], thin);
            }
        }
        Icon::ThemeSystem => {
            painter.circle_stroke(c, s * 0.65, stroke);
            let mut pts = Vec::with_capacity(9);
            for i in 0..=8 {
                let ang = -std::f32::consts::FRAC_PI_2 + (i as f32 / 8.0) * std::f32::consts::PI;
                pts.push(Pos2::new(
                    c.x + ang.cos() * s * 0.62,
                    c.y + ang.sin() * s * 0.62,
                ));
            }
            painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::Help => {
            painter.circle_stroke(c, s * 0.72, stroke);
            painter.text(
                c,
                egui::Align2::CENTER_CENTER,
                "?",
                egui::FontId::proportional(s * 1.15),
                color,
            );
        }
        Icon::Close => {
            let k = s * 0.52;
            painter.line_segment([pos2(c.x - k, c.y - k), pos2(c.x + k, c.y + k)], stroke);
            painter.line_segment([pos2(c.x + k, c.y - k), pos2(c.x - k, c.y + k)], stroke);
        }
        Icon::Grid => {
            let r = Rect::from_center_size(c, Vec2::splat(s * 1.55));
            painter.rect_stroke(r, 2.0, stroke, egui::StrokeKind::Inside);
            for t in [1.0 / 3.0, 2.0 / 3.0] {
                let x = egui::lerp(r.left()..=r.right(), t);
                let y = egui::lerp(r.top()..=r.bottom(), t);
                painter.line_segment([pos2(x, r.top()), pos2(x, r.bottom())], thin);
                painter.line_segment([pos2(r.left(), y), pos2(r.right(), y)], thin);
            }
        }
        Icon::Warning => {
            let pts = [
                pos2(c.x, c.y - s * 0.78),
                pos2(c.x + s * 0.80, c.y + s * 0.65),
                pos2(c.x - s * 0.80, c.y + s * 0.65),
            ];
            painter.add(egui::Shape::closed_line(pts.to_vec(), stroke));
            painter.line_segment(
                [pos2(c.x, c.y - s * 0.28), pos2(c.x, c.y + s * 0.16)],
                stroke,
            );
            painter.circle_filled(pos2(c.x, c.y + s * 0.40), 1.3, color);
        }
        Icon::Error => {
            painter.circle_stroke(c, s * 0.74, stroke);
            let k = s * 0.34;
            painter.line_segment([pos2(c.x - k, c.y - k), pos2(c.x + k, c.y + k)], stroke);
            painter.line_segment([pos2(c.x + k, c.y - k), pos2(c.x - k, c.y + k)], stroke);
        }
        Icon::Info => {
            painter.circle_stroke(c, s * 0.74, stroke);
            painter.circle_filled(pos2(c.x, c.y - s * 0.32), 1.3, color);
            painter.line_segment(
                [pos2(c.x, c.y - s * 0.05), pos2(c.x, c.y + s * 0.42)],
                stroke,
            );
        }
    }
}

/// Compact 28×28 toolbar icon button with optional active highlight and hover fill.
pub fn icon_button(ui: &mut egui::Ui, icon: Icon, active: bool, tooltip: &str) -> Response {
    let size = Vec2::splat(28.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let visuals = ui.style().interact_selectable(&resp, active);
    if active || resp.hovered() {
        ui.painter().rect_filled(rect, 5.0, visuals.bg_fill);
        if active {
            ui.painter()
                .rect_stroke(rect, 5.0, visuals.bg_stroke, egui::StrokeKind::Inside);
        }
    }
    let color = if active {
        ui.visuals().selection.stroke.color
    } else if resp.hovered() {
        ui.visuals().text_color()
    } else {
        ui.visuals().widgets.noninteractive.fg_stroke.color
    };
    let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(16.0));
    paint_icon(ui.painter(), icon_rect, icon, color);
    resp.on_hover_text(tooltip)
}

/// Small 20×20 icon button for dense rows (e.g. per-layer "Zoom to layer").
pub fn small_icon_button(ui: &mut egui::Ui, icon: Icon, tooltip: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, 4.0, ui.visuals().widgets.hovered.bg_fill);
    }
    let color = if resp.hovered() {
        ui.visuals().text_color()
    } else {
        ui.visuals().widgets.noninteractive.fg_stroke.color
    };
    paint_icon(
        ui.painter(),
        Rect::from_center_size(rect.center(), Vec2::splat(13.0)),
        icon,
        color,
    );
    resp.on_hover_text(tooltip)
}

/// Small 20×20 close (`×`) button used in panel headers.
pub fn close_button(ui: &mut egui::Ui, tooltip: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, 4.0, ui.visuals().widgets.hovered.bg_fill);
    }
    let color = if resp.hovered() {
        ui.visuals().text_color()
    } else {
        ui.visuals().widgets.noninteractive.fg_stroke.color
    };
    paint_icon(
        ui.painter(),
        Rect::from_center_size(rect.center(), Vec2::splat(12.0)),
        Icon::Close,
        color,
    );
    resp.on_hover_text(tooltip)
}
