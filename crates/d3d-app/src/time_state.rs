//! Phase 2 playback state machine and LRU time-slice cache (`task125`).
//!
//! Keeps scrubbing/playback responsive at 60 fps by caching decoded `Vec<f32>` time slices
//! on CPU, issuing directional prefetch hints, and supporting optional linear interpolation
//! between adjacent timesteps (surfaced with the `Interpolated` badge).

use std::collections::{HashMap, VecDeque};

pub const DEFAULT_SLICE_CACHE_CAP: usize = 24;
pub const SPEED_PRESETS: [f32; 5] = [0.25, 0.5, 1.0, 2.0, 4.0];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LoopMode {
    #[default]
    Off,
    Loop,
    PingPong,
}

impl LoopMode {
    pub fn cycle(self) -> Self {
        match self {
            LoopMode::Off => LoopMode::Loop,
            LoopMode::Loop => LoopMode::PingPong,
            LoopMode::PingPong => LoopMode::Off,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LoopMode::Off => "Once",
            LoopMode::Loop => "Loop",
            LoopMode::PingPong => "Ping-pong",
        }
    }
}

/// Playback clock and trim state bound to the active time-varying layer.
#[derive(Debug, Clone)]
pub struct PlaybackState {
    pub n_steps: usize,
    /// Continuous playhead in `[0, n_steps - 1]`.
    pub playhead: f64,
    pub playing: bool,
    pub loop_mode: LoopMode,
    /// +1 forward, -1 reverse (used by PingPong).
    pub direction: i32,
    /// Steps per second at `1.0×` speed (default 2 steps/s).
    pub base_steps_per_sec: f64,
    pub speed: f32,
    pub trim_in: usize,
    pub trim_out: usize,
    /// Default false = locked global p2–p98 range (no color flicker).
    pub per_frame_auto_range: bool,
    /// When true and playhead sits between integers, lerp adjacent slices on CPU.
    pub interpolate: bool,
    /// Whether the time bar or canvas owns playback keyboard focus.
    pub has_focus: bool,
}

impl Default for PlaybackState {
    fn default() -> Self {
        Self {
            n_steps: 0,
            playhead: 0.0,
            playing: false,
            loop_mode: LoopMode::Loop,
            direction: 1,
            base_steps_per_sec: 2.0,
            speed: 1.0,
            trim_in: 0,
            trim_out: 0,
            per_frame_auto_range: false,
            interpolate: false,
            has_focus: true,
        }
    }
}

impl PlaybackState {
    pub fn reset_for_steps(&mut self, n_steps: usize) {
        self.n_steps = n_steps;
        self.playhead = 0.0;
        self.playing = false;
        self.direction = 1;
        self.trim_in = 0;
        self.trim_out = n_steps.saturating_sub(1);
    }

    pub fn current_idx(&self) -> usize {
        if self.n_steps == 0 {
            0
        } else {
            self.playhead.floor().clamp(0.0, (self.n_steps - 1) as f64) as usize
        }
    }

    pub fn frac(&self) -> f64 {
        if self.n_steps <= 1 {
            0.0
        } else {
            let f = self.playhead - self.playhead.floor();
            f.clamp(0.0, 1.0)
        }
    }

    pub fn is_interpolated_now(&self) -> bool {
        self.interpolate
            && self.n_steps > 1
            && self.frac() > 1e-3
            && self.current_idx() + 1 < self.n_steps
    }

    pub fn clamp_trim(&mut self) {
        let max_idx = self.n_steps.saturating_sub(1);
        self.trim_in = self.trim_in.min(max_idx);
        self.trim_out = self.trim_out.min(max_idx).max(self.trim_in);
        self.playhead = self
            .playhead
            .clamp(self.trim_in as f64, self.trim_out as f64);
    }

    pub fn step(&mut self, delta: isize) {
        if self.n_steps == 0 {
            return;
        }
        self.playing = false;
        let lo = self.trim_in as isize;
        let hi = self.trim_out.min(self.n_steps - 1) as isize;
        let next = (self.current_idx() as isize + delta).clamp(lo, hi);
        self.playhead = next as f64;
        if delta < 0 {
            self.direction = -1;
        } else if delta > 0 {
            self.direction = 1;
        }
    }

    pub fn jump_start(&mut self) {
        self.playing = false;
        self.playhead = self.trim_in as f64;
        self.direction = 1;
    }

    pub fn jump_end(&mut self) {
        self.playing = false;
        self.playhead = self.trim_out.min(self.n_steps.saturating_sub(1)) as f64;
    }

    /// Advances the playhead by `dt_secs`. Returns `true` if the displayed slice changed.
    pub fn advance(&mut self, dt_secs: f64) -> bool {
        if !self.playing || self.n_steps <= 1 || dt_secs <= 0.0 {
            return false;
        }
        self.clamp_trim();
        let lo = self.trim_in as f64;
        let hi = self.trim_out as f64;
        if hi <= lo {
            self.playing = false;
            return false;
        }
        let prev = self.playhead;
        let delta =
            dt_secs * self.base_steps_per_sec * (self.speed as f64) * (self.direction as f64);
        let mut next = self.playhead + delta;
        if next > hi {
            match self.loop_mode {
                LoopMode::Off => {
                    next = hi;
                    self.playing = false;
                }
                LoopMode::Loop => {
                    let span = (hi - lo).max(1.0);
                    next = lo + (next - lo) % span;
                }
                LoopMode::PingPong => {
                    next = hi - (next - hi).min(hi - lo);
                    self.direction = -1;
                }
            }
        } else if next < lo {
            match self.loop_mode {
                LoopMode::Off => {
                    next = lo;
                    self.playing = false;
                }
                LoopMode::Loop => {
                    let span = (hi - lo).max(1.0);
                    next = hi - (lo - next) % span;
                }
                LoopMode::PingPong => {
                    next = lo + (lo - next).min(hi - lo);
                    self.direction = 1;
                }
            }
        }
        self.playhead = next;
        if self.interpolate {
            (next - prev).abs() > 1e-4
        } else {
            next.floor() != prev.floor()
        }
    }

    /// Returns up to `count` step indices ahead of the current playhead in the play direction.
    pub fn prefetch_indices(&self, count: usize) -> Vec<usize> {
        if self.n_steps == 0 || count == 0 {
            return Vec::new();
        }
        let cur = self.current_idx();
        let dir = if self.direction < 0 { -1isize } else { 1isize };
        let lo = self.trim_in as isize;
        let hi = self.trim_out.min(self.n_steps - 1) as isize;
        let mut out = Vec::with_capacity(count);
        for k in 1..=count {
            let mut idx = cur as isize + dir * (k as isize);
            if idx > hi {
                if self.loop_mode == LoopMode::Loop && hi > lo {
                    idx = lo + (idx - lo) % (hi - lo + 1);
                } else {
                    break;
                }
            } else if idx < lo {
                if self.loop_mode == LoopMode::Loop && hi > lo {
                    idx = hi - (lo - idx) % (hi - lo + 1);
                } else {
                    break;
                }
            }
            out.push(idx as usize);
        }
        out
    }
}

/// Bounded LRU cache of decoded time slices keyed by `(source_key, var_name, time_idx)`.
pub struct SliceCache {
    cap: usize,
    entries: HashMap<(String, String, usize), Vec<f32>>,
    order: VecDeque<(String, String, usize)>,
}

impl Default for SliceCache {
    fn default() -> Self {
        Self::new(DEFAULT_SLICE_CACHE_CAP)
    }
}

impl SliceCache {
    pub fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(2),
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    pub fn contains(&self, source_key: &str, var: &str, idx: usize) -> bool {
        self.entries
            .contains_key(&(source_key.to_string(), var.to_string(), idx))
    }

    pub fn get(&mut self, source_key: &str, var: &str, idx: usize) -> Option<&[f32]> {
        let key = (source_key.to_string(), var.to_string(), idx);
        if !self.entries.contains_key(&key) {
            return None;
        }
        self.order.retain(|k| k != &key);
        self.order.push_back(key.clone());
        self.entries.get(&key).map(|v| v.as_slice())
    }

    pub fn insert(&mut self, source_key: String, var: String, idx: usize, values: Vec<f32>) {
        let key = (source_key, var, idx);
        if self.entries.contains_key(&key) {
            self.order.retain(|k| k != &key);
        } else {
            while self.entries.len() >= self.cap {
                if let Some(evicted) = self.order.pop_front() {
                    self.entries.remove(&evicted);
                } else {
                    break;
                }
            }
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, values);
    }

    /// Drops all cached slices belonging to an unloaded source.
    pub fn remove_source(&mut self, source_key: &str) {
        self.entries.retain(|(k, _, _), _| k != source_key);
        self.order.retain(|(k, _, _)| k != source_key);
    }

    pub fn cached_flags(&self, source_key: &str, var: &str, n_steps: usize) -> Vec<bool> {
        (0..n_steps)
            .map(|i| self.contains(source_key, var, i))
            .collect()
    }
}

/// Linearly interpolates two scalar slices while preserving dry/NaN cells honestly.
pub fn interpolate_slices(a: &[f32], b: &[f32], t: f32) -> Vec<f32> {
    let t = t.clamp(0.0, 1.0);
    let len = a.len().min(b.len());
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let va = a[i];
        let vb = b[i];
        if va.is_finite() && vb.is_finite() {
            out.push(va * (1.0 - t) + vb * t);
        } else if t < 0.5 {
            out.push(va);
        } else {
            out.push(vb);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_loop_pingpong_and_trim() {
        let mut p = PlaybackState::default();
        p.reset_for_steps(10);
        p.trim_in = 2;
        p.trim_out = 5;
        p.playhead = 5.0;
        p.playing = true;
        p.loop_mode = LoopMode::PingPong;
        p.base_steps_per_sec = 2.0;
        p.advance(0.6);
        assert_eq!(p.direction, -1);
        assert!(p.playhead < 5.0 && p.playhead >= 2.0);
        p.jump_start();
        assert_eq!(p.current_idx(), 2);
        p.jump_end();
        assert_eq!(p.current_idx(), 5);
    }

    #[test]
    fn lru_slice_cache_evicts_oldest() {
        let mut c = SliceCache::new(2);
        c.insert("a".into(), "s1".into(), 0, vec![0.0]);
        c.insert("a".into(), "s1".into(), 1, vec![1.0]);
        let _ = c.get("a", "s1", 0);
        c.insert("a".into(), "s1".into(), 2, vec![2.0]);
        assert!(c.contains("a", "s1", 0));
        assert!(!c.contains("a", "s1", 1));
        assert!(c.contains("a", "s1", 2));
    }

    #[test]
    fn interpolate_preserves_dry_nan() {
        let out = interpolate_slices(&[0.0, f32::NAN, 10.0], &[10.0, 5.0, f32::NAN], 0.25);
        assert!((out[0] - 2.5).abs() < 1e-6);
        assert!(out[1].is_nan());
        assert!((out[2] - 10.0).abs() < 1e-6);
    }
}
