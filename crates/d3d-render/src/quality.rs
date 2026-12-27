//! Quality mode policy + total-frame-time adaptive governor with hysteresis.
//! Never reallocates MSAA targets — callers switch between preallocated 1× and 4× targets.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use d3d_core::Quality;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QualityDecision {
    pub sample_count: u32,
    /// Minimum tile `p90` edge length (screen px) required to draw edges.
    pub edge_px_threshold: f64,
    /// Minimum tile `median` node spacing (screen px) required to draw nodes.
    pub node_px_threshold: f64,
    /// Cell screen size below which the overview preview raster is drawn.
    pub preview_cell_px: f64,
    /// `true` when `Auto` has temporarily stepped down below High quality.
    pub stepped_down: bool,
    /// Governor level index (`0` = High, `1` = Balanced, `2` = Fast).
    pub level: u8,
}

pub struct QualityGovernor {
    samples_ms: VecDeque<f64>,
    auto_level: u8, // 0 = High (4x), 1 = Balanced (1x), 2 = Fast (1x + higher LOD)
    last_change: Instant,
    good_since: Option<Instant>,
}

impl Default for QualityGovernor {
    fn default() -> Self {
        Self {
            samples_ms: VecDeque::with_capacity(64),
            auto_level: 0,
            last_change: Instant::now() - Duration::from_secs(10),
            good_since: None,
        }
    }
}

impl QualityGovernor {
    const WINDOW: usize = 30;
    const STEP_DOWN_MS: f64 = 14.5; // total frame ms (egui + map) approaching 60 fps cap
    const RECOVER_MS: f64 = 9.0;
    const COOLDOWN: Duration = Duration::from_secs(2);
    const RECOVER_HOLD: Duration = Duration::from_secs(4);

    /// Records one total frame time (egui + map, ms) and updates the `Auto` level with hysteresis.
    pub fn record_frame_ms(&mut self, frame_ms: f64, mode: Quality) {
        if !frame_ms.is_finite() || frame_ms <= 0.0 || frame_ms > 500.0 {
            return;
        }
        if self.samples_ms.len() >= Self::WINDOW {
            self.samples_ms.pop_front();
        }
        self.samples_ms.push_back(frame_ms);
        if mode != Quality::Auto || self.samples_ms.len() < 12 {
            return;
        }
        let avg: f64 = self.samples_ms.iter().sum::<f64>() / self.samples_ms.len() as f64;
        let now = Instant::now();
        if avg > Self::STEP_DOWN_MS {
            self.good_since = None;
            if self.auto_level < 2 && now.duration_since(self.last_change) >= Self::COOLDOWN {
                self.auto_level += 1;
                self.last_change = now;
                self.samples_ms.clear();
            }
        } else if avg < Self::RECOVER_MS {
            let since = *self.good_since.get_or_insert(now);
            if self.auto_level > 0
                && now.duration_since(since) >= Self::RECOVER_HOLD
                && now.duration_since(self.last_change) >= Self::COOLDOWN
            {
                self.auto_level -= 1;
                self.last_change = now;
                self.good_since = None;
                self.samples_ms.clear();
            }
        } else {
            self.good_since = None;
        }
    }

    pub fn decide(&self, mode: Quality) -> QualityDecision {
        let (level, stepped_down) = match mode {
            Quality::High => (0, false),
            Quality::Balanced => (1, false),
            Quality::Fast => (2, false),
            Quality::Auto => (self.auto_level, self.auto_level > 0),
        };
        match level {
            0 => QualityDecision {
                sample_count: 4,
                edge_px_threshold: 2.0,
                node_px_threshold: 5.0,
                preview_cell_px: 1.2,
                stepped_down,
                level,
            },
            1 => QualityDecision {
                sample_count: 1,
                edge_px_threshold: 3.0,
                node_px_threshold: 8.0,
                preview_cell_px: 1.6,
                stepped_down,
                level,
            },
            _ => QualityDecision {
                sample_count: 1,
                edge_px_threshold: 6.0,
                node_px_threshold: 14.0,
                preview_cell_px: 2.5,
                stepped_down,
                level,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_modes_ignore_governor() {
        let mut g = QualityGovernor::default();
        for _ in 0..40 {
            g.record_frame_ms(40.0, Quality::High);
        }
        assert_eq!(g.decide(Quality::High).sample_count, 4);
        assert_eq!(g.decide(Quality::Balanced).sample_count, 1);
        assert_eq!(g.decide(Quality::Fast).edge_px_threshold, 6.0);
    }

    #[test]
    fn auto_steps_down_under_sustained_load() {
        let mut g = QualityGovernor::default();
        assert_eq!(g.decide(Quality::Auto).level, 0);
        for _ in 0..20 {
            g.record_frame_ms(22.0, Quality::Auto);
        }
        let d = g.decide(Quality::Auto);
        assert_eq!(d.level, 1);
        assert!(d.stepped_down);
        assert_eq!(d.sample_count, 1);
    }
}
