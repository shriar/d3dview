//! About dialog and window-title helpers (`d3dview`).

use eframe::egui::{self, Align, Align2, Color32, CornerRadius, Layout, RichText, Stroke, Vec2};

use crate::theme::Palette;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Window title: `d3dview 0.1.0 — <file_name>` when a file is open, else `d3dview 0.1.0`.
pub fn window_title(file_name: Option<&str>) -> String {
    let base = format!("d3dview {APP_VERSION}");
    match file_name.filter(|s| !s.is_empty()) {
        Some(name) => format!("{base} — {name}"),
        None => base,
    }
}

/// Compact modal-style About card styled with the active palette.
pub fn show_about_dialog(
    ctx: &egui::Context,
    palette: Palette,
    open: &mut bool,
    report: &d3d_render::AdapterReport,
) {
    let mut close_clicked = false;
    egui::Window::new("About d3dview")
        .open(open)
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .default_width(340.0)
        .show(ctx, |ui| {
            ui.set_width(340.0);
            egui::Frame::NONE
                .fill(palette.bg_elevated)
                .stroke(Stroke::new(1.0, palette.border_subtle))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(egui::Margin::same(14))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(format!("d3dview {}", APP_VERSION))
                                .size(18.0)
                                .strong()
                                .color(palette.text_primary),
                        );
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new(
                                "Fast Delft3D UGRID / D-Flow FM grid & map viewer — Phase 2",
                            )
                            .size(12.5)
                            .color(palette.text_secondary),
                        );
                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(8.0);

                        about_row(
                            ui,
                            palette,
                            "Adapter",
                            &format!(
                                "{} ({}, {})",
                                report.name, report.backend, report.device_type
                            ),
                        );
                        about_row(ui, palette, "NetCDF", "netCDF-C (linked dynamically)");
                        about_row(ui, palette, "License", "MIT");
                        about_row(
                            ui,
                            palette,
                            "Log directory",
                            &d3d_core::logging::log_dir().display().to_string(),
                        );

                        ui.add_space(12.0);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let close = egui::Button::new(
                                RichText::new("Close").color(Color32::WHITE).size(13.0),
                            )
                            .fill(palette.accent_primary)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(6))
                            .min_size(Vec2::new(88.0, 28.0));
                            if ui.add(close).clicked() {
                                close_clicked = true;
                            }
                        });
                    });
                });
        });
    if close_clicked {
        *open = false;
    }
}

fn about_row(ui: &mut egui::Ui, palette: Palette, label: &str, value: &str) {
    ui.label(
        RichText::new(label)
            .size(11.0)
            .color(palette.text_secondary),
    );
    ui.add(egui::Label::new(RichText::new(value).size(12.0).color(palette.text_primary)).wrap());
    ui.add_space(5.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_title_includes_version_and_optional_file() {
        assert_eq!(window_title(None), format!("d3dview {APP_VERSION}"));
        assert_eq!(window_title(Some("")), format!("d3dview {APP_VERSION}"));
        assert_eq!(
            window_title(Some("grid_net.nc")),
            format!("d3dview {APP_VERSION} — grid_net.nc")
        );
    }
}
