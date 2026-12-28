//! Persisted UI layout state (`schema_version: 1`) saved atomically to
//! `d3d_core::logging::config_dir()/ui_layout.json`.

use std::path::{Path, PathBuf};

use d3d_core::{Quality, logging};
use serde::{Deserialize, Serialize};

use crate::theme::{ThemeMode, UiScale, spacing};

pub const UI_LAYOUT_SCHEMA_VERSION: u32 = 1;
pub const MAX_RECENTS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LeftTab {
    #[default]
    Layers,
    Variables,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RightTab {
    #[default]
    Inspector,
    Statistics,
    Station,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SecondaryCrsReadout {
    #[default]
    AutoUtm,
    Off,
}

impl SecondaryCrsReadout {
    pub fn label(self) -> &'static str {
        match self {
            SecondaryCrsReadout::AutoUtm => "Auto UTM",
            SecondaryCrsReadout::Off => "Lon/Lat only",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiLayoutState {
    pub schema_version: u32,
    pub show_left: bool,
    pub show_right: bool,
    pub show_log: bool,
    pub left_width: f32,
    pub right_width: f32,
    pub log_height: f32,
    pub left_tab: LeftTab,
    pub right_tab: RightTab,
    pub theme_mode: ThemeMode,
    pub ui_scale: UiScale,
    pub quality: Quality,
    pub secondary_crs: SecondaryCrsReadout,
    pub show_colorbar: bool,
    pub show_scale_bar: bool,
    pub show_graticule: bool,
    pub recent_files: Vec<String>,
}

impl Default for UiLayoutState {
    fn default() -> Self {
        Self {
            schema_version: UI_LAYOUT_SCHEMA_VERSION,
            show_left: true,
            show_right: true,
            show_log: false, // closed by default per UX spec §4
            left_width: spacing::LEFT_DEFAULT,
            right_width: spacing::RIGHT_DEFAULT,
            log_height: spacing::LOG_DEFAULT,
            left_tab: LeftTab::Layers,
            right_tab: RightTab::Inspector,
            theme_mode: ThemeMode::System,
            ui_scale: UiScale::Auto,
            quality: Quality::Auto,
            secondary_crs: SecondaryCrsReadout::AutoUtm,
            show_colorbar: true,
            show_scale_bar: true,
            show_graticule: false,
            recent_files: Vec::new(),
        }
    }
}

impl UiLayoutState {
    /// Clamps persisted sizes into safe bounds so bad values can never hide panels off-screen.
    pub fn sanitized(mut self) -> Self {
        self.schema_version = UI_LAYOUT_SCHEMA_VERSION;
        self.left_width = clamp_finite(
            self.left_width,
            spacing::LEFT_DEFAULT,
            spacing::LEFT_MIN,
            spacing::LEFT_MAX,
        );
        self.right_width = clamp_finite(
            self.right_width,
            spacing::RIGHT_DEFAULT,
            spacing::RIGHT_MIN,
            spacing::RIGHT_MAX,
        );
        self.log_height = clamp_finite(
            self.log_height,
            spacing::LOG_DEFAULT,
            spacing::LOG_MIN,
            spacing::LOG_MAX,
        );
        self.recent_files.truncate(MAX_RECENTS);
        self
    }

    /// Resets layout geometry/visibility/theme without clearing recent files.
    pub fn reset_layout(&mut self) {
        let recents = std::mem::take(&mut self.recent_files);
        *self = Self::default();
        self.recent_files = recents;
    }

    pub fn push_recent(&mut self, path: impl Into<String>) {
        let p = path.into();
        self.recent_files.retain(|x| x != &p);
        self.recent_files.insert(0, p);
        self.recent_files.truncate(MAX_RECENTS);
    }
}

fn clamp_finite(v: f32, default: f32, min: f32, max: f32) -> f32 {
    if v.is_finite() {
        v.clamp(min, max)
    } else {
        default
    }
}

pub fn default_layout_path() -> PathBuf {
    logging::config_dir().join("ui_layout.json")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadOutcome {
    Loaded,
    Missing,
    Fallback(String),
}

pub fn load_layout(path: &Path) -> (UiLayoutState, LoadOutcome) {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return (UiLayoutState::default(), LoadOutcome::Missing);
        }
        Err(e) => {
            return (
                UiLayoutState::default(),
                LoadOutcome::Fallback(format!("Could not read layout config: {e}")),
            );
        }
    };
    let parsed: UiLayoutState = match serde_json::from_str(&text) {
        Ok(s) => s,
        Err(e) => {
            return (
                UiLayoutState::default(),
                LoadOutcome::Fallback(format!("Layout config corrupt ({e}); reset to defaults")),
            );
        }
    };
    if parsed.schema_version != UI_LAYOUT_SCHEMA_VERSION {
        let v = parsed.schema_version;
        return (
            UiLayoutState::default(),
            LoadOutcome::Fallback(format!(
                "Layout config schema v{v} unsupported (expected v{UI_LAYOUT_SCHEMA_VERSION}); reset to defaults"
            )),
        );
    }
    (parsed.sanitized(), LoadOutcome::Loaded)
}

/// Atomically writes `ui_layout.json` via a temp file + rename in the same directory.
pub fn save_layout(path: &Path, state: &UiLayoutState) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_string_pretty(state)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(&tmp, json.as_bytes())?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("d3dview-layout-test-{tag}-{nanos}.json"))
    }

    #[test]
    fn missing_file_returns_defaults() {
        let p = temp_path("missing");
        let (st, outcome) = load_layout(&p);
        assert_eq!(outcome, LoadOutcome::Missing);
        assert!(st.show_left && st.show_right && !st.show_log);
        assert_eq!(st.schema_version, UI_LAYOUT_SCHEMA_VERSION);
    }

    #[test]
    fn corrupt_file_falls_back_cleanly() {
        let p = temp_path("corrupt");
        std::fs::write(&p, "{not valid json").unwrap();
        let (st, outcome) = load_layout(&p);
        assert!(matches!(outcome, LoadOutcome::Fallback(_)));
        assert_eq!(st.left_width, spacing::LEFT_DEFAULT);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn wrong_schema_version_falls_back() {
        let p = temp_path("schema");
        std::fs::write(&p, r#"{"schema_version": 99}"#).unwrap();
        let (st, outcome) = load_layout(&p);
        assert!(matches!(outcome, LoadOutcome::Fallback(_)));
        assert_eq!(st.schema_version, UI_LAYOUT_SCHEMA_VERSION);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn round_trip_persists_and_sanitizes() {
        let p = temp_path("roundtrip");
        let mut st = UiLayoutState {
            show_left: false,
            left_width: 9999.0, // should clamp
            right_width: 12.0,  // should clamp
            theme_mode: ThemeMode::Light,
            ui_scale: UiScale::S125,
            quality: Quality::Balanced,
            ..Default::default()
        };
        st.push_recent("/tmp/a.nc");
        save_layout(&p, &st).unwrap();
        let (loaded, outcome) = load_layout(&p);
        assert_eq!(outcome, LoadOutcome::Loaded);
        assert!(!loaded.show_left);
        assert_eq!(loaded.left_width, spacing::LEFT_MAX);
        assert_eq!(loaded.right_width, spacing::RIGHT_MIN);
        assert_eq!(loaded.theme_mode, ThemeMode::Light);
        assert_eq!(loaded.ui_scale, UiScale::S125);
        assert_eq!(loaded.quality, Quality::Balanced);
        assert_eq!(loaded.recent_files, vec!["/tmp/a.nc"]);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn reset_layout_preserves_recents() {
        let mut st = UiLayoutState {
            show_left: false,
            show_log: true,
            ..Default::default()
        };
        st.push_recent("/tmp/grid.nc");
        st.reset_layout();
        assert!(st.show_left && !st.show_log);
        assert_eq!(st.recent_files, vec!["/tmp/grid.nc"]);
    }
}
