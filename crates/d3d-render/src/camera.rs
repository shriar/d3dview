//! Pure f64 2D map camera, eased zoom/fit animation, Web Mercator inverse, and dynamic UTM.

use std::time::Instant;

use d3d_core::ViewState;
use d3d_core::geo::WGS84_A;

use crate::tiles::TileAabb;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera2D {
    pub center_x: f64,
    pub center_y: f64,
    pub pixels_per_meter: f64,
}

impl Default for Camera2D {
    fn default() -> Self {
        Self {
            center_x: 0.0,
            center_y: 0.0,
            pixels_per_meter: 1e-3,
        }
    }
}

impl From<ViewState> for Camera2D {
    fn from(v: ViewState) -> Self {
        Self {
            center_x: v.center_x,
            center_y: v.center_y,
            pixels_per_meter: v.pixels_per_meter.max(1e-9),
        }
    }
}

impl From<Camera2D> for ViewState {
    fn from(c: Camera2D) -> Self {
        Self {
            center_x: c.center_x,
            center_y: c.center_y,
            pixels_per_meter: c.pixels_per_meter,
        }
    }
}

impl Camera2D {
    pub const MIN_PPM: f64 = 1e-6;
    pub const MAX_PPM: f64 = 500.0;

    /// Computes a camera fitting `bounds` cleanly inside `viewport_px` with fractional padding.
    pub fn fit_bounds(bounds: TileAabb, viewport_w: f64, viewport_h: f64, pad_frac: f64) -> Self {
        let vw = viewport_w.max(1.0);
        let vh = viewport_h.max(1.0);
        let bw = (bounds.max_x - bounds.min_x).max(1.0);
        let bh = (bounds.max_y - bounds.min_y).max(1.0);
        let usable = (1.0 - 2.0 * pad_frac.clamp(0.0, 0.4)).max(0.1);
        let ppm = ((vw * usable) / bw)
            .min((vh * usable) / bh)
            .clamp(Self::MIN_PPM, Self::MAX_PPM);
        Self {
            center_x: (bounds.min_x + bounds.max_x) * 0.5,
            center_y: (bounds.min_y + bounds.max_y) * 0.5,
            pixels_per_meter: ppm,
        }
    }

    pub fn screen_to_world(&self, px: [f64; 2], viewport_w: f64, viewport_h: f64) -> [f64; 2] {
        let dx_px = px[0] - viewport_w * 0.5;
        let dy_px = viewport_h * 0.5 - px[1];
        [
            self.center_x + dx_px / self.pixels_per_meter,
            self.center_y + dy_px / self.pixels_per_meter,
        ]
    }

    pub fn world_to_screen(&self, world: [f64; 2], viewport_w: f64, viewport_h: f64) -> [f64; 2] {
        [
            viewport_w * 0.5 + (world[0] - self.center_x) * self.pixels_per_meter,
            viewport_h * 0.5 - (world[1] - self.center_y) * self.pixels_per_meter,
        ]
    }

    pub fn visible_bounds(&self, viewport_w: f64, viewport_h: f64) -> TileAabb {
        let hw = (viewport_w.max(1.0) * 0.5) / self.pixels_per_meter;
        let hh = (viewport_h.max(1.0) * 0.5) / self.pixels_per_meter;
        TileAabb {
            min_x: self.center_x - hw,
            min_y: self.center_y - hh,
            max_x: self.center_x + hw,
            max_y: self.center_y + hh,
        }
    }

    /// CPU f64 subtraction `(tile_origin - camera_center)` cast to f32 for the shader uniform.
    /// Never subtract large Web Mercator coordinates in WGSL.
    pub fn tile_rel_origin(&self, tile_origin: [f64; 2]) -> [f32; 2] {
        [
            (tile_origin[0] - self.center_x) as f32,
            (tile_origin[1] - self.center_y) as f32,
        ]
    }

    /// Pans the camera so the world moves by `delta_px` screen pixels (drag right → view shifts left).
    pub fn pan_by_pixels(&mut self, delta_px: [f64; 2]) {
        self.center_x -= delta_px[0] / self.pixels_per_meter;
        self.center_y += delta_px[1] / self.pixels_per_meter;
    }

    /// Returns a new camera zoomed by `factor` while keeping the exact f64 world point under
    /// `cursor_px` fixed on screen.
    pub fn zoomed_at_cursor(
        &self,
        cursor_px: [f64; 2],
        viewport_w: f64,
        viewport_h: f64,
        factor: f64,
    ) -> Self {
        let anchor = self.screen_to_world(cursor_px, viewport_w, viewport_h);
        let new_ppm = (self.pixels_per_meter * factor).clamp(Self::MIN_PPM, Self::MAX_PPM);
        let dx_px = cursor_px[0] - viewport_w * 0.5;
        let dy_px = viewport_h * 0.5 - cursor_px[1];
        Self {
            center_x: anchor[0] - dx_px / new_ppm,
            center_y: anchor[1] - dy_px / new_ppm,
            pixels_per_meter: new_ppm,
        }
    }
}

/// Eased 120–250 ms animation between two `Camera2D` states (log-interpolates scale).
pub struct CameraAnimator {
    start: Camera2D,
    target: Camera2D,
    started_at: Instant,
    duration_secs: f64,
}

impl CameraAnimator {
    pub fn new(start: Camera2D, target: Camera2D, duration_ms: u64) -> Self {
        Self {
            start,
            target,
            started_at: Instant::now(),
            duration_secs: (duration_ms.max(1) as f64) / 1000.0,
        }
    }

    pub fn target(&self) -> Camera2D {
        self.target
    }

    /// Advances the animation and returns `(camera, finished)`.
    pub fn sample(&self) -> (Camera2D, bool) {
        let raw_t = (self.started_at.elapsed().as_secs_f64() / self.duration_secs).clamp(0.0, 1.0);
        // Cubic ease-out for crisp deceleration
        let t = 1.0 - (1.0 - raw_t).powi(3);
        let ln_ppm =
            self.start.pixels_per_meter.ln() * (1.0 - t) + self.target.pixels_per_meter.ln() * t;
        let cam = Camera2D {
            center_x: self.start.center_x + (self.target.center_x - self.start.center_x) * t,
            center_y: self.start.center_y + (self.target.center_y - self.start.center_y) * t,
            pixels_per_meter: ln_ppm.exp(),
        };
        (cam, raw_t >= 1.0)
    }
}

/// Inverse Web Mercator (metres → lon/lat degrees on WGS84 sphere).
pub fn inverse_web_mercator(x: f64, y: f64) -> [f64; 2] {
    let lon = (x / WGS84_A).to_degrees();
    let lat = (2.0 * (y / WGS84_A).exp().atan() - std::f64::consts::FRAC_PI_2).to_degrees();
    [lon, lat]
}

/// Computes dynamic UTM zone label from longitude/latitude (never hardcoded `UTM 46N`).
pub fn dynamic_utm_label(lon_deg: f64, lat_deg: f64) -> String {
    let wrapped = (lon_deg + 180.0).rem_euclid(360.0);
    let zone = ((wrapped / 6.0).floor() as i32 + 1).clamp(1, 60);
    let hemi = if lat_deg >= 0.0 { 'N' } else { 'S' };
    format!("UTM {zone}{hemi}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use d3d_core::geo::web_mercator_xy;

    #[test]
    fn cursor_anchored_zoom_preserves_world_point() {
        let cam = Camera2D {
            center_x: 10_040_000.0,
            center_y: 2_600_000.0,
            pixels_per_meter: 0.05,
        };
        let cursor = [312.0, 488.0];
        let before = cam.screen_to_world(cursor, 1280.0, 800.0);
        let zoomed = cam.zoomed_at_cursor(cursor, 1280.0, 800.0, 3.25);
        let after = zoomed.screen_to_world(cursor, 1280.0, 800.0);
        assert!((before[0] - after[0]).abs() < 1e-6);
        assert!((before[1] - after[1]).abs() < 1e-6);
    }

    #[test]
    fn rel_origin_retains_sub_millimetre_precision_at_mercator_scale() {
        let origin = [10_042_345.678_9, 2_612_345.678_9];
        let cam = Camera2D {
            center_x: 10_042_345.123_4,
            center_y: 2_612_345.123_4,
            pixels_per_meter: 10.0,
        };
        let rel = cam.tile_rel_origin(origin);
        assert!((rel[0] - 0.5555).abs() < 1e-4);
        assert!((rel[1] - 0.5555).abs() < 1e-4);
    }

    #[test]
    fn inverse_web_mercator_round_trips() {
        let xy = web_mercator_xy(90.4125, 22.8312);
        let ll = inverse_web_mercator(xy[0], xy[1]);
        assert!((ll[0] - 90.4125).abs() < 1e-9);
        assert!((ll[1] - 22.8312).abs() < 1e-9);
    }

    #[test]
    fn dynamic_utm_zones_match_bob_extent() {
        assert_eq!(dynamic_utm_label(80.5, 16.0), "UTM 44N");
        assert_eq!(dynamic_utm_label(86.0, 20.0), "UTM 45N");
        assert_eq!(dynamic_utm_label(90.5, 22.8), "UTM 46N");
        assert_eq!(dynamic_utm_label(97.5, 16.0), "UTM 47N");
        assert_eq!(dynamic_utm_label(90.5, -10.0), "UTM 46S");
    }
}
