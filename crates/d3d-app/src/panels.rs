//! Fixed collapsible panel views, toolbar, status bar, Welcome screen, toasts, and modals
//! implementing `docs/ux-spec.md` §3–§10 on `egui 0.38.1` (`egui::Panel`).

use d3d_core::Quality;
use d3d_render::AdapterReport;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, Frame, Layout, Margin, RichText, Stroke, Vec2,
};

use crate::icons::{Icon, close_button, icon_button};
use crate::layout::{LeftTab, RightTab, SecondaryCrsReadout, UiLayoutState};
use crate::theme::{Palette, ThemeMode, UiScale, spacing};
use crate::ui_state::{AppLog, ErrorDialog, LogLevel, MAX_VISIBLE_TOASTS, ToastAction, ToastQueue};

pub enum ShellAction {
    OpenStub,
    FitStub,
    ZoomBoxToggle,
    HistoryBack,
    HistoryForward,
    OpenRecent(String),
    RemoveRecent(String),
    CancelLoad,
    ToggleLeft,
    ToggleRight,
    ToggleLog,
    ToggleCanvasOnly,
    ResetLayout,
    CycleTheme,
    SetTheme(ThemeMode),
    SetUiScale(UiScale),
    SetQuality(Quality),
    SetSecondaryCrs(SecondaryCrsReadout),
    ToggleHelp,
    TogglePerfHud,
    DismissToast(u64),
    ToastViewLog,
    CopyText(String, &'static str),
    ClearLog,
    OpenLogPath,
    CloseErrorDialog,
    RequestRedraw,
    SelectScalar(ScalarChoice),
    StyleChanged,
    ResetRange,
    SymmetricRange,
    ZoomInEdges,
    ForceEdgesToggle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarChoice {
    Flat,
    NodeZ,
    FaceArea,
    EdgeLength,
}

impl ScalarChoice {
    pub fn label(self) -> &'static str {
        match self {
            ScalarChoice::Flat => "Flat mesh",
            ScalarChoice::NodeZ => "z (node, m)",
            ScalarChoice::FaceArea => "area (face, m²)",
            ScalarChoice::EdgeLength => "edge_length (edge, m)",
        }
    }
}

fn quality_label(q: Quality) -> &'static str {
    match q {
        Quality::Auto => "Auto",
        Quality::High => "High",
        Quality::Balanced => "Balanced",
        Quality::Fast => "Fast",
    }
}

fn theme_icon(mode: ThemeMode) -> Icon {
    match mode {
        ThemeMode::Dark => Icon::ThemeDark,
        ThemeMode::Light => Icon::ThemeLight,
        ThemeMode::System => Icon::ThemeSystem,
    }
}

pub fn show_toolbar(
    ui: &mut egui::Ui,
    palette: Palette,
    layout: &mut UiLayoutState,
    zoom_box_mode: bool,
    actions: &mut Vec<ShellAction>,
) {
    let frame = Frame::NONE
        .fill(palette.bg_panel)
        .inner_margin(Margin::symmetric(10, 6))
        .stroke(Stroke::new(1.0, palette.border_subtle));
    egui::Panel::top("toolbar")
        .exact_size(spacing::TOOLBAR_HEIGHT)
        .frame(frame)
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if icon_button(ui, Icon::Open, false, "Open file or workspace (Ctrl+O)").clicked() {
                    actions.push(ShellAction::OpenStub);
                }
                if icon_button(ui, Icon::Fit, false, "Zoom to fit (F)").clicked() {
                    actions.push(ShellAction::FitStub);
                }
                if icon_button(
                    ui,
                    Icon::ZoomBox,
                    zoom_box_mode,
                    "Zoom box mode (Shift+drag anytime)",
                )
                .clicked()
                {
                    actions.push(ShellAction::ZoomBoxToggle);
                }
                ui.separator();
                if icon_button(ui, Icon::Back, false, "Previous view (Alt+←)").clicked() {
                    actions.push(ShellAction::HistoryBack);
                }
                if icon_button(ui, Icon::Forward, false, "Next view (Alt+→)").clicked() {
                    actions.push(ShellAction::HistoryForward);
                }
                ui.separator();

                ui.menu_button("View", |ui| {
                    let mut left = layout.show_left;
                    if ui.checkbox(&mut left, "Layers & Variables (L)").changed() {
                        actions.push(ShellAction::ToggleLeft);
                    }
                    let mut right = layout.show_right;
                    if ui
                        .checkbox(&mut right, "Inspector & Statistics (P)")
                        .changed()
                    {
                        actions.push(ShellAction::ToggleRight);
                    }
                    let mut log = layout.show_log;
                    if ui.checkbox(&mut log, "Log").changed() {
                        actions.push(ShellAction::ToggleLog);
                    }
                    ui.separator();
                    let mut cb = layout.show_colorbar;
                    if ui.checkbox(&mut cb, "Colorbar").changed() {
                        layout.show_colorbar = cb;
                        actions.push(ShellAction::RequestRedraw);
                    }
                    let mut sb = layout.show_scale_bar;
                    if ui.checkbox(&mut sb, "Scale bar").changed() {
                        layout.show_scale_bar = sb;
                        actions.push(ShellAction::RequestRedraw);
                    }
                    let mut gr = layout.show_graticule;
                    if ui.checkbox(&mut gr, "Graticule").changed() {
                        layout.show_graticule = gr;
                        actions.push(ShellAction::RequestRedraw);
                    }
                    ui.separator();
                    ui.menu_button("Theme", |ui| {
                        for m in [ThemeMode::System, ThemeMode::Dark, ThemeMode::Light] {
                            if ui
                                .selectable_label(layout.theme_mode == m, m.label())
                                .clicked()
                            {
                                actions.push(ShellAction::SetTheme(m));
                                ui.close();
                            }
                        }
                    });
                    ui.menu_button("UI scale", |ui| {
                        for s in UiScale::ALL {
                            if ui
                                .selectable_label(layout.ui_scale == s, s.label())
                                .clicked()
                            {
                                actions.push(ShellAction::SetUiScale(s));
                                ui.close();
                            }
                        }
                    });
                    ui.menu_button("Secondary coords", |ui| {
                        for c in [SecondaryCrsReadout::AutoUtm, SecondaryCrsReadout::Off] {
                            if ui
                                .selectable_label(layout.secondary_crs == c, c.label())
                                .clicked()
                            {
                                actions.push(ShellAction::SetSecondaryCrs(c));
                                ui.close();
                            }
                        }
                    });
                    ui.separator();
                    if ui.button("Canvas-only (Tab)").clicked() {
                        actions.push(ShellAction::ToggleCanvasOnly);
                        ui.close();
                    }
                    if ui.button("Perf HUD (F3)").clicked() {
                        actions.push(ShellAction::TogglePerfHud);
                        ui.close();
                    }
                    if ui.button("Reset layout").clicked() {
                        actions.push(ShellAction::ResetLayout);
                        ui.close();
                    }
                });

                ui.separator();
                if icon_button(
                    ui,
                    Icon::Layers,
                    layout.show_left,
                    "Toggle Layers & Variables panel (L)",
                )
                .clicked()
                {
                    actions.push(ShellAction::ToggleLeft);
                }
                if icon_button(
                    ui,
                    Icon::Inspector,
                    layout.show_right,
                    "Toggle Inspector & Statistics panel (P)",
                )
                .clicked()
                {
                    actions.push(ShellAction::ToggleRight);
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, Icon::Help, false, "Keyboard shortcuts (F1)").clicked() {
                        actions.push(ShellAction::ToggleHelp);
                    }
                    if icon_button(
                        ui,
                        theme_icon(layout.theme_mode),
                        false,
                        &format!("Theme: {} (click to cycle)", layout.theme_mode.label()),
                    )
                    .clicked()
                    {
                        actions.push(ShellAction::CycleTheme);
                    }
                    ui.separator();
                    let cur_q = layout.quality;
                    egui::ComboBox::from_id_salt("quality_selector")
                        .selected_text(format!("Quality: {}", quality_label(cur_q)))
                        .width(124.0)
                        .show_ui(ui, |ui| {
                            for q in [
                                Quality::Auto,
                                Quality::High,
                                Quality::Balanced,
                                Quality::Fast,
                            ] {
                                if ui.selectable_label(cur_q == q, quality_label(q)).clicked() {
                                    actions.push(ShellAction::SetQuality(q));
                                }
                            }
                        });
                });
            });
        });
}

fn tab_button(ui: &mut egui::Ui, palette: Palette, selected: bool, label: &str) -> bool {
    let text = RichText::new(label).size(12.5).color(if selected {
        palette.text_primary
    } else {
        palette.text_secondary
    });
    let resp = ui.add(
        egui::Button::new(text)
            .fill(if selected {
                palette.bg_selected
            } else {
                Color32::TRANSPARENT
            })
            .stroke(if selected {
                Stroke::new(1.0, palette.accent_primary)
            } else {
                Stroke::NONE
            })
            .corner_radius(CornerRadius::same(spacing::RADIUS_SM)),
    );
    resp.clicked()
}

pub fn show_left_panel(
    ui: &mut egui::Ui,
    palette: Palette,
    layout: &mut UiLayoutState,
    open_files: &[String],
    actions: &mut Vec<ShellAction>,
) {
    let frame = Frame::NONE
        .fill(palette.bg_panel)
        .inner_margin(Margin::symmetric(
            spacing::PANEL_PAD_X,
            spacing::PANEL_PAD_Y,
        ))
        .stroke(Stroke::new(1.0, palette.border_subtle));
    let resp = egui::Panel::left("left_panel")
        .resizable(true)
        .default_size(layout.left_width)
        .size_range(spacing::LEFT_MIN..=spacing::LEFT_MAX)
        .frame(frame)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if tab_button(ui, palette, layout.left_tab == LeftTab::Layers, "Layers") {
                    layout.left_tab = LeftTab::Layers;
                }
                if tab_button(
                    ui,
                    palette,
                    layout.left_tab == LeftTab::Variables,
                    "Variables",
                ) {
                    layout.left_tab = LeftTab::Variables;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if close_button(ui, "Hide left panel (L)").clicked() {
                        actions.push(ShellAction::ToggleLeft);
                    }
                });
            });
            ui.separator();
            match layout.left_tab {
                LeftTab::Layers => {
                    if open_files.is_empty() {
                        ui.add_space(12.0);
                        ui.label(
                            RichText::new("No layers loaded")
                                .color(palette.text_secondary)
                                .size(13.0),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("Drop a *_net.nc or .pli file onto the window, or press Ctrl+O.")
                                .color(palette.text_disabled)
                                .size(11.5),
                        );
                    } else {
                        for f in open_files {
                            ui.collapsing(f, |ui| {
                                ui.label(
                                    RichText::new("Layer tree & toggles arrive in M4a (task114).")
                                        .color(palette.text_secondary)
                                        .size(11.5),
                                );
                            });
                        }
                    }
                }
                LeftTab::Variables => {
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new("CF variable browser")
                            .color(palette.text_secondary)
                            .size(13.0),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Shows data variables only (hides index/aux/grid-mapping vars by default) once a grid is open in M4a.",
                        )
                        .color(palette.text_disabled)
                        .size(11.5),
                    );
                }
            }
        });
    layout.left_width = resp
        .response
        .rect
        .width()
        .clamp(spacing::LEFT_MIN, spacing::LEFT_MAX);
}

pub struct InspectorState<'a> {
    pub has_mesh: bool,
    pub has_z: bool,
    pub choice: ScalarChoice,
    pub style: &'a mut d3d_render::ScalarStyle,
    pub draw_edges: &'a mut bool,
    pub force_edges: &'a mut bool,
}

pub fn show_right_panel(
    ui: &mut egui::Ui,
    palette: Palette,
    layout: &mut UiLayoutState,
    report: &AdapterReport,
    insp: InspectorState<'_>,
    actions: &mut Vec<ShellAction>,
) {
    let frame = Frame::NONE
        .fill(palette.bg_panel)
        .inner_margin(Margin::symmetric(
            spacing::PANEL_PAD_X,
            spacing::PANEL_PAD_Y,
        ))
        .stroke(Stroke::new(1.0, palette.border_subtle));
    let resp = egui::Panel::right("right_panel")
        .resizable(true)
        .default_size(layout.right_width)
        .size_range(spacing::RIGHT_MIN..=spacing::RIGHT_MAX)
        .frame(frame)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if tab_button(
                    ui,
                    palette,
                    layout.right_tab == RightTab::Inspector,
                    "Inspector",
                ) {
                    layout.right_tab = RightTab::Inspector;
                }
                if tab_button(
                    ui,
                    palette,
                    layout.right_tab == RightTab::Statistics,
                    "Statistics",
                ) {
                    layout.right_tab = RightTab::Statistics;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if close_button(ui, "Hide right panel (P)").clicked() {
                        actions.push(ShellAction::ToggleRight);
                    }
                });
            });
            ui.separator();
            match layout.right_tab {
                RightTab::Inspector => {
                    if !insp.has_mesh {
                        ui.add_space(12.0);
                        ui.label(
                            RichText::new("No active layer")
                                .color(palette.text_secondary)
                                .size(13.0),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("Open a *_net.nc grid to style scalars, colormaps, stretch, and ranges.")
                                .color(palette.text_disabled)
                                .size(11.5),
                        );
                    } else {
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            ui.label(
                                RichText::new("Scalar field")
                                    .size(11.5)
                                    .color(palette.text_secondary),
                            );
                            egui::ComboBox::from_id_salt("scalar_choice")
                                .selected_text(insp.choice.label())
                                .width(220.0)
                                .show_ui(ui, |ui| {
                                    for c in [
                                        ScalarChoice::NodeZ,
                                        ScalarChoice::FaceArea,
                                        ScalarChoice::EdgeLength,
                                        ScalarChoice::Flat,
                                    ] {
                                        if c == ScalarChoice::NodeZ && !insp.has_z {
                                            continue;
                                        }
                                        if ui.selectable_label(insp.choice == c, c.label()).clicked()
                                        {
                                            actions.push(ShellAction::SelectScalar(c));
                                        }
                                    }
                                });

                            if insp.choice != ScalarChoice::Flat {
                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new("Colormap")
                                        .size(11.5)
                                        .color(palette.text_secondary),
                                );
                                let cur_cm = insp.style.colormap;
                                egui::ComboBox::from_id_salt("colormap_choice")
                                    .selected_text(cur_cm.label())
                                    .width(220.0)
                                    .show_ui(ui, |ui| {
                                        for cm in d3d_render::Colormap::ALL {
                                            if ui
                                                .selectable_label(cur_cm == cm, cm.label())
                                                .clicked()
                                            {
                                                insp.style.colormap = cm;
                                                actions.push(ShellAction::StyleChanged);
                                            }
                                        }
                                    });
                                if ui
                                    .checkbox(&mut insp.style.reverse, "Reverse colormap")
                                    .changed()
                                {
                                    actions.push(ShellAction::StyleChanged);
                                }

                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new("Stretch")
                                        .size(11.5)
                                        .color(palette.text_secondary),
                                );
                                ui.horizontal(|ui| {
                                    for (s, lbl) in [
                                        (d3d_core::Stretch::Linear, "Linear"),
                                        (d3d_core::Stretch::Symlog, "Symlog"),
                                        (d3d_core::Stretch::Power, "Power"),
                                    ] {
                                        if ui
                                            .selectable_label(insp.style.stretch == s, lbl)
                                            .clicked()
                                        {
                                            insp.style.stretch = s;
                                            actions.push(ShellAction::StyleChanged);
                                        }
                                    }
                                });

                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new("Range")
                                        .size(11.5)
                                        .color(palette.text_secondary),
                                );
                                ui.horizontal(|ui| {
                                    if ui
                                        .add(
                                            egui::DragValue::new(&mut insp.style.range_min)
                                                .speed(0.1)
                                                .prefix("min "),
                                        )
                                        .changed()
                                    {
                                        actions.push(ShellAction::StyleChanged);
                                    }
                                    if ui
                                        .add(
                                            egui::DragValue::new(&mut insp.style.range_max)
                                                .speed(0.1)
                                                .prefix("max "),
                                        )
                                        .changed()
                                    {
                                        actions.push(ShellAction::StyleChanged);
                                    }
                                });
                                ui.horizontal(|ui| {
                                    if ui.small_button("Reset (p2–p98)").clicked() {
                                        actions.push(ShellAction::ResetRange);
                                    }
                                    if ui.small_button("Sym 0").clicked() {
                                        actions.push(ShellAction::SymmetricRange);
                                    }
                                });
                                if ui
                                    .checkbox(&mut insp.style.clip, "Clip out-of-range")
                                    .changed()
                                {
                                    actions.push(ShellAction::StyleChanged);
                                }
                                if ui
                                    .checkbox(&mut insp.style.show_nan_swatch, "Show NaN gray")
                                    .changed()
                                {
                                    actions.push(ShellAction::StyleChanged);
                                }
                            }

                            ui.add_space(8.0);
                            if ui
                                .add(
                                    egui::Slider::new(&mut insp.style.opacity, 0.05..=1.0)
                                        .text("Opacity"),
                                )
                                .changed()
                            {
                                actions.push(ShellAction::StyleChanged);
                            }
                            ui.add_space(6.0);
                            if ui.checkbox(insp.draw_edges, "Show mesh edges (LOD)").changed() {
                                actions.push(ShellAction::StyleChanged);
                            }
                            if ui.checkbox(insp.force_edges, "Bypass edge LOD").changed() {
                                actions.push(ShellAction::StyleChanged);
                            }
                        });
                    }
                    ui.add_space(12.0);
                    ui.separator();
                    ui.label(
                        RichText::new("Renderer")
                            .color(palette.text_secondary)
                            .size(11.5),
                    );
                    ui.label(RichText::new(&report.name).size(12.0));
                    ui.label(
                        RichText::new(format!("{} · {}", report.backend, report.device_type))
                            .color(palette.text_secondary)
                            .size(11.5),
                    );
                }
                RightTab::Statistics => {
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new("No dataset loaded")
                            .color(palette.text_secondary)
                            .size(13.0),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Background counts, z percentiles, fill/NaN count, geodesic edge lengths, total area, and CRS appear here in M4b.",
                        )
                        .color(palette.text_disabled)
                        .size(11.5),
                    );
                }
            }
        });
    layout.right_width = resp
        .response
        .rect
        .width()
        .clamp(spacing::RIGHT_MIN, spacing::RIGHT_MAX);
}

pub fn show_log_panel(
    ui: &mut egui::Ui,
    palette: Palette,
    layout: &mut UiLayoutState,
    log: &mut AppLog,
    actions: &mut Vec<ShellAction>,
) {
    let frame = Frame::NONE
        .fill(palette.bg_panel)
        .inner_margin(Margin::symmetric(
            spacing::PANEL_PAD_X,
            spacing::PANEL_PAD_Y,
        ))
        .stroke(Stroke::new(1.0, palette.border_subtle));
    let resp = egui::Panel::bottom("log_panel")
        .resizable(true)
        .default_size(layout.log_height)
        .size_range(spacing::LOG_MIN..=spacing::LOG_MAX)
        .frame(frame)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Log").strong().size(12.5));
                ui.separator();
                ui.toggle_value(&mut log.filter_info, "Info");
                ui.toggle_value(&mut log.filter_warn, "Warn");
                ui.toggle_value(&mut log.filter_error, "Error");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if close_button(ui, "Hide Log panel").clicked() {
                        actions.push(ShellAction::ToggleLog);
                    }
                    if ui.small_button("Open log path").clicked() {
                        actions.push(ShellAction::OpenLogPath);
                    }
                    if ui.small_button("Clear").clicked() {
                        actions.push(ShellAction::ClearLog);
                    }
                    if ui.small_button("Copy").clicked() {
                        actions.push(ShellAction::CopyText(log.as_text(), "Log copied"));
                    }
                });
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    for e in log.visible_entries() {
                        let color = match e.level {
                            LogLevel::Info => palette.text_secondary,
                            LogLevel::Warn => palette.status_warn,
                            LogLevel::Error => palette.status_error,
                        };
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(&e.timestamp)
                                    .monospace()
                                    .size(11.0)
                                    .color(palette.text_disabled),
                            );
                            ui.label(
                                RichText::new(format!("[{}]", e.level.label()))
                                    .monospace()
                                    .size(11.0)
                                    .color(color),
                            );
                            ui.label(
                                RichText::new(&e.message)
                                    .monospace()
                                    .size(11.5)
                                    .color(palette.text_primary),
                            );
                        });
                    }
                    if log.count() == 0 {
                        ui.label(
                            RichText::new("No log entries yet.")
                                .color(palette.text_disabled)
                                .size(11.5),
                        );
                    }
                });
        });
    layout.log_height = resp
        .response
        .rect
        .height()
        .clamp(spacing::LOG_MIN, spacing::LOG_MAX);
}

/// Reserved Phase 2 time-bar slot (`task117` / `task120`).
/// Always hidden (`0 px`) when no time-varying layer is loaded (all of Phase 1).
pub fn show_time_bar_slot(ui: &mut egui::Ui, palette: Palette, has_time_data: bool) {
    if !has_time_data {
        return;
    }
    let frame = Frame::NONE
        .fill(palette.bg_panel)
        .inner_margin(Margin::symmetric(10, 6))
        .stroke(Stroke::new(1.0, palette.border_subtle));
    egui::Panel::bottom("time_bar")
        .exact_size(44.0)
        .frame(frame)
        .show(ui, |ui| {
            ui.label(
                RichText::new("Time bar slot reserved for Phase 2 (task117)")
                    .color(palette.text_secondary)
                    .size(12.0),
            );
        });
}

pub struct StatusInfo<'a> {
    pub report: &'a AdapterReport,
    pub ppp: f32,
    pub open_count: usize,
    pub cursor_text: &'a str,
    pub crs_label: &'a str,
    pub loading: Option<(&'a str, f32)>,
    pub stepped_down: bool,
    pub gpu_mb: f64,
}

pub fn show_status_bar(
    ui: &mut egui::Ui,
    palette: Palette,
    layout: &UiLayoutState,
    info: StatusInfo<'_>,
    actions: &mut Vec<ShellAction>,
) {
    let frame = Frame::NONE
        .fill(palette.bg_panel)
        .inner_margin(Margin::symmetric(10, 3))
        .stroke(Stroke::new(1.0, palette.border_subtle));
    egui::Panel::bottom("status_bar")
        .exact_size(spacing::STATUS_HEIGHT)
        .frame(frame)
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                if let Some((stage, frac)) = info.loading {
                    ui.add(
                        egui::ProgressBar::new(frac.clamp(0.0, 1.0))
                            .desired_width(140.0)
                            .text(format!("{stage} {:>3.0}%", frac * 100.0)),
                    );
                    if ui.small_button("Cancel").clicked() {
                        actions.push(ShellAction::CancelLoad);
                    }
                } else {
                    let ready_text = if info.open_count == 0 {
                        "Ready · No file loaded · Drag & drop anywhere to open".to_string()
                    } else {
                        format!("Ready · {} file(s)", info.open_count)
                    };
                    ui.label(
                        RichText::new(ready_text)
                            .size(11.5)
                            .color(palette.text_secondary),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("ppp {:.2}", info.ppp))
                            .size(11.5)
                            .color(palette.text_disabled),
                    );
                    ui.separator();
                    ui.label(
                        RichText::new(format!(
                            "GPU: {} ({}){}",
                            short_gpu_name(&info.report.name),
                            quality_label(layout.quality),
                            if info.gpu_mb > 0.05 {
                                format!(" · {:.1} MB", info.gpu_mb)
                            } else {
                                String::new()
                            }
                        ))
                        .size(11.5)
                        .color(palette.text_secondary),
                    );
                    let dot_color = if info.stepped_down {
                        palette.status_warn
                    } else {
                        palette.status_ok
                    };
                    let (dot_rect, dot_resp) =
                        ui.allocate_exact_size(Vec2::splat(8.0), egui::Sense::hover());
                    ui.painter()
                        .circle_filled(dot_rect.center(), 3.5, dot_color);
                    if info.stepped_down {
                        dot_resp
                            .on_hover_text("Auto quality stepped down to maintain smooth 60 fps");
                    }
                    if !info.crs_label.is_empty() {
                        ui.separator();
                        ui.label(
                            RichText::new(info.crs_label)
                                .size(11.5)
                                .color(palette.text_secondary),
                        );
                    }
                    ui.separator();
                    ui.label(
                        RichText::new(info.cursor_text)
                            .size(11.5)
                            .color(palette.text_secondary),
                    );
                });
            });
        });
}

fn short_gpu_name(name: &str) -> String {
    let trimmed = name.replace("NVIDIA GeForce ", "").replace("Intel(R) ", "");
    if trimmed.chars().count() > 26 {
        format!("{}…", trimmed.chars().take(25).collect::<String>())
    } else {
        trimmed
    }
}

pub fn show_welcome_overlay(
    ctx: &egui::Context,
    palette: Palette,
    layout: &UiLayoutState,
    canvas_rect: egui::Rect,
    drag_hovering: bool,
    actions: &mut Vec<ShellAction>,
) {
    let card_w = 430.0_f32.min((canvas_rect.width() - 32.0).max(260.0));
    egui::Area::new(egui::Id::unique("welcome_card"))
        .fixed_pos(canvas_rect.center())
        .pivot(Align2::CENTER_CENTER)
        .show(ctx, |ui| {
            let border = if drag_hovering {
                Stroke::new(2.0, palette.accent_primary)
            } else {
                Stroke::new(1.0, palette.border_subtle)
            };
            Frame::NONE
                .fill(palette.bg_elevated.linear_multiply(0.96))
                .stroke(border)
                .corner_radius(CornerRadius::same(spacing::RADIUS_LG))
                .inner_margin(Margin::same(24))
                .show(ui, |ui| {
                    ui.set_width(card_w);
                    ui.vertical_centered(|ui| {
                        let (irec, _) =
                            ui.allocate_exact_size(Vec2::splat(36.0), egui::Sense::hover());
                        crate::icons::paint_icon(
                            ui.painter(),
                            irec,
                            Icon::Grid,
                            palette.accent_primary,
                        );
                        ui.add_space(10.0);
                        ui.label(
                            RichText::new(if drag_hovering {
                                "Release to open file"
                            } else {
                                "Drop a Delft3D grid file here"
                            })
                            .size(18.0)
                            .color(palette.text_primary),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("or click Open (Ctrl+O)")
                                .size(13.0)
                                .color(palette.text_secondary),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("Supports FM UGRID *_net.nc (netCDF3/4) & .pli")
                                .size(11.5)
                                .color(palette.text_disabled),
                        );
                        ui.add_space(16.0);
                        ui.horizontal(|ui| {
                            let btn = egui::Button::new(
                                RichText::new("Open File…").color(Color32::WHITE).size(13.0),
                            )
                            .fill(palette.accent_primary)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(spacing::RADIUS_MD))
                            .min_size(Vec2::new(132.0, spacing::PRIMARY_H));
                            if ui.add(btn).clicked() {
                                actions.push(ShellAction::OpenStub);
                            }
                            if ui
                                .add(
                                    egui::Button::new("Open Workspace")
                                        .min_size(Vec2::new(132.0, spacing::PRIMARY_H)),
                                )
                                .clicked()
                            {
                                actions.push(ShellAction::OpenStub);
                            }
                        });
                    });

                    if !layout.recent_files.is_empty() {
                        ui.add_space(16.0);
                        ui.separator();
                        ui.label(
                            RichText::new("Recent")
                                .size(12.0)
                                .color(palette.text_secondary),
                        );
                        ui.add_space(4.0);
                        for path in &layout.recent_files {
                            let exists = std::path::Path::new(path).exists();
                            let name = std::path::Path::new(path)
                                .file_name()
                                .map(|s| s.to_string_lossy().to_string())
                                .unwrap_or_else(|| path.clone());
                            ui.horizontal(|ui| {
                                let txt = RichText::new(&name).size(12.5).color(if exists {
                                    palette.text_primary
                                } else {
                                    palette.text_disabled
                                });
                                if ui
                                    .add(egui::Button::new(txt).frame(false))
                                    .on_hover_text(path)
                                    .clicked()
                                {
                                    actions.push(ShellAction::OpenRecent(path.clone()));
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if close_button(ui, "Remove from recent").clicked() {
                                        actions.push(ShellAction::RemoveRecent(path.clone()));
                                    }
                                    if !exists {
                                        ui.label(
                                            RichText::new("missing")
                                                .size(11.0)
                                                .color(palette.status_warn),
                                        );
                                    }
                                });
                            });
                        }
                    }
                });
        });
}

pub fn show_toasts(
    ctx: &egui::Context,
    palette: Palette,
    toasts: &ToastQueue,
    actions: &mut Vec<ShellAction>,
) -> Option<u64> {
    if toasts.items.is_empty() {
        return None;
    }
    let mut hovered_id = None;
    let visible_start = toasts.items.len().saturating_sub(MAX_VISIBLE_TOASTS);
    egui::Area::new(egui::Id::unique("toast_stack"))
        .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-14.0, -38.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.set_max_width(360.0);
            for toast in &toasts.items[visible_start..] {
                let (icon, accent) = match toast.level {
                    LogLevel::Info => (Icon::Info, palette.accent_primary),
                    LogLevel::Warn => (Icon::Warning, palette.status_warn),
                    LogLevel::Error => (Icon::Error, palette.status_error),
                };
                let resp = Frame::NONE
                    .fill(palette.bg_elevated)
                    .stroke(Stroke::new(1.0, accent.linear_multiply(0.75)))
                    .corner_radius(CornerRadius::same(spacing::RADIUS_MD))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (ir, _) =
                                ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::hover());
                            crate::icons::paint_icon(ui.painter(), ir, icon, accent);
                            ui.label(
                                RichText::new(&toast.message)
                                    .size(12.5)
                                    .color(palette.text_primary),
                            );
                            if let Some(ToastAction::ViewLog) = toast.action
                                && ui.small_button("View log").clicked()
                            {
                                actions.push(ShellAction::ToastViewLog);
                                actions.push(ShellAction::DismissToast(toast.id));
                            }
                            if close_button(ui, "Dismiss").clicked() {
                                actions.push(ShellAction::DismissToast(toast.id));
                            }
                        });
                    })
                    .response;
                if resp.hovered() {
                    hovered_id = Some(toast.id);
                }
                ui.add_space(6.0);
            }
        });
    hovered_id
}

pub fn show_error_dialog(
    ctx: &egui::Context,
    palette: Palette,
    dialog: &ErrorDialog,
    actions: &mut Vec<ShellAction>,
) {
    let mut open = true;
    egui::Window::new(&dialog.title)
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .default_width(440.0)
        .show(ctx, |ui| {
            ui.label(
                RichText::new(&dialog.message)
                    .size(13.0)
                    .color(palette.text_primary),
            );
            if !dialog.hint.is_empty() {
                ui.add_space(6.0);
                ui.label(
                    RichText::new(&dialog.hint)
                        .size(12.0)
                        .color(palette.text_secondary),
                );
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("Copy diagnostics").clicked() {
                    actions.push(ShellAction::CopyText(
                        dialog.diagnostics.clone(),
                        "Diagnostics copied",
                    ));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Close").clicked() {
                        actions.push(ShellAction::CloseErrorDialog);
                    }
                });
            });
        });
    if !open {
        actions.push(ShellAction::CloseErrorDialog);
    }
}

pub fn show_shortcut_sheet(ctx: &egui::Context, palette: Palette, open: &mut bool) {
    egui::Window::new("Keyboard shortcuts (F1)")
        .open(open)
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .default_width(500.0)
        .show(ctx, |ui| {
            egui::Grid::new("shortcuts_grid")
                .num_columns(2)
                .spacing([24.0, 6.0])
                .show(ui, |ui| {
                    for (k, d) in [
                        ("Ctrl+O", "Open file or workspace"),
                        ("Ctrl+S", "Save workspace (M4b)"),
                        ("Ctrl+Shift+S", "Export screenshot PNG (M4b)"),
                        ("Ctrl+Z / Ctrl+Shift+Z", "Undo / Redo layer edits (M4a)"),
                        ("F", "Zoom to fit"),
                        ("Shift+drag", "Zoom box"),
                        ("Alt+← / Alt+→", "View history Back / Forward"),
                        ("L", "Toggle Layers / Variables panel"),
                        ("P", "Toggle Inspector / Statistics panel"),
                        ("Tab", "Canvas-only mode"),
                        ("Esc", "Close dialog / clear / cancel"),
                        ("F1", "Show this shortcut sheet"),
                        ("F3", "Toggle Perf HUD"),
                    ] {
                        ui.label(
                            RichText::new(k)
                                .monospace()
                                .size(12.0)
                                .color(palette.accent_primary),
                        );
                        ui.label(RichText::new(d).size(12.5).color(palette.text_primary));
                        ui.end_row();
                    }
                });
            ui.add_space(10.0);
            ui.separator();
            ui.label(
                RichText::new("Reserved for Phase 2 (time-varying map playback)")
                    .size(11.5)
                    .color(palette.text_secondary),
            );
            ui.add_space(4.0);
            egui::Grid::new("shortcuts_p2")
                .num_columns(2)
                .spacing([24.0, 4.0])
                .show(ui, |ui| {
                    for (k, d) in [
                        ("Space", "Play / Pause (canvas or time bar focus only)"),
                        ("← / →", "Step ±1 timestep (canvas or time bar focus only)"),
                        ("Home / End", "Jump to start / end timestep"),
                        ("Shift+L", "Cycle Loop mode (never L — L stays Layers)"),
                    ] {
                        ui.label(
                            RichText::new(k)
                                .monospace()
                                .size(12.0)
                                .color(palette.text_disabled),
                        );
                        ui.label(RichText::new(d).size(12.0).color(palette.text_secondary));
                        ui.end_row();
                    }
                });
        });
}

pub struct PerfHudInfo<'a> {
    pub report: &'a AdapterReport,
    pub quality: Quality,
    pub stepped_down: bool,
    pub fps: f64,
    pub frame_ms: f64,
    pub stats: d3d_render::FrameStats,
    pub offscreen_renders: u64,
    pub target_resizes: u64,
    pub target_size: (u32, u32),
}

pub fn show_perf_hud(ctx: &egui::Context, palette: Palette, info: PerfHudInfo<'_>) {
    egui::Area::new(egui::Id::unique("perf_hud"))
        .anchor(Align2::LEFT_TOP, Vec2::new(12.0, 12.0))
        .show(ctx, |ui| {
            Frame::NONE
                .fill(palette.bg_elevated.linear_multiply(0.92))
                .stroke(Stroke::new(1.0, palette.border_subtle))
                .corner_radius(CornerRadius::same(spacing::RADIUS_MD))
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("Perf HUD (F3)")
                            .strong()
                            .size(11.5)
                            .color(palette.accent_primary),
                    );
                    ui.label(
                        RichText::new(format!("{} [{}]", info.report.name, info.report.backend))
                            .monospace()
                            .size(11.0),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{:.1} fps · {:.2} ms · {}× MSAA · {}",
                            info.fps,
                            info.frame_ms,
                            info.stats.sample_count,
                            if info.stepped_down {
                                "Auto (stepped down)"
                            } else {
                                quality_label(info.quality)
                            }
                        ))
                        .monospace()
                        .size(11.0),
                    );
                    ui.label(
                        RichText::new(format!(
                            "tiles: {}/{} (up {}) · preview: {} · tris: {} · lines: {}",
                            info.stats.visible_tiles,
                            info.stats.total_tiles,
                            info.stats.uploaded_tiles,
                            info.stats.used_preview,
                            info.stats.triangles_submitted,
                            info.stats.lines_submitted
                        ))
                        .monospace()
                        .size(11.0),
                    );
                    ui.label(
                        RichText::new(format!(
                            "target: {}×{} · gpu: {:.1} MB · geom_up: {} · renders: {} · resizes: {}",
                            info.target_size.0,
                            info.target_size.1,
                            info.stats.gpu_bytes as f64 / (1024.0 * 1024.0),
                            info.stats.geom_uploads_since_style,
                            info.offscreen_renders,
                            info.target_resizes
                        ))
                        .monospace()
                        .size(11.0)
                        .color(palette.text_secondary),
                    );
                });
        });
}
