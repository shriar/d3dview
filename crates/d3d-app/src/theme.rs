//! Design tokens from `docs/ux-spec.md` §5 (Dark default + Light), UI scale, and font setup.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle,
    Visuals,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    System,
    Dark,
    Light,
}

impl ThemeMode {
    pub fn label(self) -> &'static str {
        match self {
            ThemeMode::System => "System",
            ThemeMode::Dark => "Dark",
            ThemeMode::Light => "Light",
        }
    }

    pub fn resolve_dark(self, system: Option<egui::Theme>) -> bool {
        match self {
            ThemeMode::Dark => true,
            ThemeMode::Light => false,
            ThemeMode::System => !matches!(system, Some(egui::Theme::Light)),
        }
    }

    pub fn cycle(self) -> Self {
        match self {
            ThemeMode::System => ThemeMode::Dark,
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::System,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UiScale {
    #[default]
    Auto,
    S100,
    S125,
    S150,
    S200,
}

impl UiScale {
    pub const ALL: [UiScale; 5] = [
        UiScale::Auto,
        UiScale::S100,
        UiScale::S125,
        UiScale::S150,
        UiScale::S200,
    ];

    pub fn label(self) -> &'static str {
        match self {
            UiScale::Auto => "Auto (system)",
            UiScale::S100 => "100%",
            UiScale::S125 => "125%",
            UiScale::S150 => "150%",
            UiScale::S200 => "200%",
        }
    }

    pub fn zoom_factor(self) -> f32 {
        match self {
            UiScale::Auto | UiScale::S100 => 1.0,
            UiScale::S125 => 1.25,
            UiScale::S150 => 1.5,
            UiScale::S200 => 2.0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub bg_canvas: Color32,
    pub bg_panel: Color32,
    pub bg_elevated: Color32,
    pub bg_hover: Color32,
    pub bg_selected: Color32,
    pub border_subtle: Color32,
    pub border_strong: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_disabled: Color32,
    pub accent_primary: Color32,
    #[allow(dead_code)] // M2/M3 hover state token from docs/ux-spec.md
    pub accent_hover: Color32,
    pub status_ok: Color32,
    pub status_warn: Color32,
    pub status_error: Color32,
    #[allow(dead_code)] // M3 NaN swatch token from docs/ux-spec.md
    pub nan_swatch: Color32,
    #[allow(dead_code)] // M4b selection outline token from docs/ux-spec.md
    pub map_selection: Color32,
}

impl Palette {
    pub const DARK: Self = Self {
        dark: true,
        bg_canvas: Color32::from_rgb(0x0F, 0x14, 0x1B),
        bg_panel: Color32::from_rgb(0x16, 0x1C, 0x24),
        bg_elevated: Color32::from_rgb(0x1E, 0x26, 0x30),
        bg_hover: Color32::from_rgb(0x26, 0x30, 0x3D),
        bg_selected: Color32::from_rgb(0x1F, 0x3A, 0x52),
        border_subtle: Color32::from_rgb(0x26, 0x30, 0x3B),
        border_strong: Color32::from_rgb(0x3A, 0x48, 0x58),
        text_primary: Color32::from_rgb(0xE6, 0xEC, 0xF2),
        text_secondary: Color32::from_rgb(0x9A, 0xA7, 0xB5),
        text_disabled: Color32::from_rgb(0x5F, 0x6B, 0x78),
        accent_primary: Color32::from_rgb(0x3B, 0x9A, 0xD9),
        accent_hover: Color32::from_rgb(0x52, 0xAC, 0xE6),
        status_ok: Color32::from_rgb(0x3F, 0xB9, 0x84),
        status_warn: Color32::from_rgb(0xE0, 0xA6, 0x3E),
        status_error: Color32::from_rgb(0xE0, 0x61, 0x5A),
        nan_swatch: Color32::from_rgb(0x55, 0x5E, 0x68),
        map_selection: Color32::from_rgb(0xFF, 0xB8, 0x4D),
    };

    pub const LIGHT: Self = Self {
        dark: false,
        bg_canvas: Color32::from_rgb(0xE8, 0xED, 0xF2),
        bg_panel: Color32::from_rgb(0xF7, 0xF9, 0xFB),
        bg_elevated: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        bg_hover: Color32::from_rgb(0xEB, 0xF0, 0xF5),
        bg_selected: Color32::from_rgb(0xDC, 0xEB, 0xFA),
        border_subtle: Color32::from_rgb(0xD7, 0xDE, 0xE6),
        border_strong: Color32::from_rgb(0xB2, 0xBF, 0xC9),
        text_primary: Color32::from_rgb(0x16, 0x1E, 0x27),
        text_secondary: Color32::from_rgb(0x4E, 0x5D, 0x6C),
        text_disabled: Color32::from_rgb(0x8F, 0x9C, 0xA8),
        accent_primary: Color32::from_rgb(0x1A, 0x73, 0xB8),
        accent_hover: Color32::from_rgb(0x15, 0x5E, 0x98),
        status_ok: Color32::from_rgb(0x1E, 0x82, 0x58),
        status_warn: Color32::from_rgb(0x9E, 0x6A, 0x0A),
        status_error: Color32::from_rgb(0xC0, 0x35, 0x2E),
        nan_swatch: Color32::from_rgb(0xB8, 0xC0, 0xC8),
        map_selection: Color32::from_rgb(0xD9, 0x77, 0x06),
    };

    pub fn for_dark(is_dark: bool) -> Self {
        if is_dark { Self::DARK } else { Self::LIGHT }
    }

    pub fn canvas_clear_wgpu(&self) -> wgpu::Color {
        let [r, g, b, _] = self.bg_canvas.to_array();
        wgpu::Color {
            r: r as f64 / 255.0,
            g: g as f64 / 255.0,
            b: b as f64 / 255.0,
            a: 1.0,
        }
    }
}

#[allow(dead_code)]
pub mod spacing {
    pub const UNIT: f32 = 4.0;
    pub const PANEL_PAD_X: i8 = 10;
    pub const PANEL_PAD_Y: i8 = 8;
    pub const TOOLBAR_HEIGHT: f32 = 40.0;
    pub const STATUS_HEIGHT: f32 = 26.0;
    pub const TAB_HEADER_HEIGHT: f32 = 30.0;
    pub const LEFT_DEFAULT: f32 = 260.0;
    pub const LEFT_MIN: f32 = 180.0;
    pub const LEFT_MAX: f32 = 480.0;
    pub const RIGHT_DEFAULT: f32 = 280.0;
    pub const RIGHT_MIN: f32 = 220.0;
    pub const RIGHT_MAX: f32 = 480.0;
    pub const LOG_DEFAULT: f32 = 180.0;
    pub const LOG_MIN: f32 = 100.0;
    pub const LOG_MAX: f32 = 360.0;
    pub const RADIUS_SM: u8 = 4;
    pub const RADIUS_MD: u8 = 6;
    pub const RADIUS_LG: u8 = 8;
    pub const CONTROL_H: f32 = 26.0;
    pub const PRIMARY_H: f32 = 30.0;
}

/// Installs the single embedded Inter TTF bytes (`d3d_core::INTER_REGULAR`) into egui.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "inter".to_owned(),
        Arc::new(FontData::from_static(d3d_core::INTER_REGULAR)),
    );
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "inter".to_owned());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .push("inter".to_owned());
    ctx.set_fonts(fonts);
}

/// Applies the spec palette, typography, spacing, and radii to the egui context.
pub fn apply_theme(ctx: &egui::Context, palette: Palette, ui_scale: UiScale) {
    let mut visuals = if palette.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    visuals.panel_fill = palette.bg_panel;
    visuals.window_fill = palette.bg_elevated;
    visuals.extreme_bg_color = palette.bg_canvas;
    visuals.faint_bg_color = palette.bg_hover;
    visuals.override_text_color = Some(palette.text_primary);
    visuals.window_corner_radius = CornerRadius::same(spacing::RADIUS_LG);
    visuals.menu_corner_radius = CornerRadius::same(spacing::RADIUS_MD);
    visuals.window_stroke = Stroke::new(1.0, palette.border_subtle);
    visuals.selection.bg_fill = palette.bg_selected;
    visuals.selection.stroke = Stroke::new(1.5, palette.accent_primary);
    visuals.hyperlink_color = palette.accent_primary;
    visuals.warn_fg_color = palette.status_warn;
    visuals.error_fg_color = palette.status_error;

    // Subtle crisp widgets
    visuals.widgets.noninteractive.bg_fill = palette.bg_panel;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette.border_subtle);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, palette.text_secondary);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(spacing::RADIUS_SM);

    visuals.widgets.inactive.bg_fill = palette.bg_elevated;
    visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, palette.border_subtle);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, palette.text_primary);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(spacing::RADIUS_SM);

    visuals.widgets.hovered.bg_fill = palette.bg_hover;
    visuals.widgets.hovered.weak_bg_fill = palette.bg_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, palette.border_strong);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, palette.text_primary);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(spacing::RADIUS_SM);

    visuals.widgets.active.bg_fill = palette.bg_selected;
    visuals.widgets.active.weak_bg_fill = palette.bg_selected;
    visuals.widgets.active.bg_stroke = Stroke::new(1.5, palette.accent_primary);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, palette.text_primary);
    visuals.widgets.active.corner_radius = CornerRadius::same(spacing::RADIUS_SM);

    visuals.widgets.open.bg_fill = palette.bg_selected;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, palette.accent_primary);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, palette.text_primary);
    visuals.widgets.open.corner_radius = CornerRadius::same(spacing::RADIUS_SM);

    ctx.set_visuals(visuals);

    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(8.0, 4.0);
        style.spacing.interact_size = egui::vec2(26.0, spacing::CONTROL_H);
        style.interaction.tooltip_delay = 0.30; // 300 ms per UX spec §8
        style.animation_time = 0.08; // 80 ms hover transition per UX spec §8

        style.text_styles.insert(
            TextStyle::Heading,
            FontId::new(18.0, FontFamily::Proportional),
        );
        style
            .text_styles
            .insert(TextStyle::Body, FontId::new(13.0, FontFamily::Proportional));
        style.text_styles.insert(
            TextStyle::Button,
            FontId::new(13.0, FontFamily::Proportional),
        );
        style.text_styles.insert(
            TextStyle::Small,
            FontId::new(11.5, FontFamily::Proportional),
        );
        style.text_styles.insert(
            TextStyle::Monospace,
            FontId::new(12.0, FontFamily::Monospace),
        );
    });

    if (ctx.zoom_factor() - ui_scale.zoom_factor()).abs() > 0.001 {
        ctx.set_zoom_factor(ui_scale.zoom_factor());
    }
}
