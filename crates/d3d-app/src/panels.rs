//! Fixed collapsible panel views, toolbar, status bar, Welcome screen, toasts, and modals
//! implementing `docs/ux-spec.md` §3–§10 on `egui 0.38.1` (`egui::Panel`).

use d3d_core::stats::MeshStats;
use d3d_core::{LayerKind, LayerSpec, Quality, VariableClass};
use d3d_render::AdapterReport;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, Frame, Layout, Margin, RichText, Sense, Stroke,
    Vec2,
};

use crate::icons::{Icon, close_button, icon_button, small_icon_button};
use crate::layout::{LeftTab, RightTab, SecondaryCrsReadout, UiLayoutState};
use crate::plot_window::GridSeriesRequest;
use crate::series::{PointSeries, show_point_series_card};
use crate::station_ui::{StationUiState, show_station_panel};
use crate::theme::{Palette, ThemeMode, UiScale, spacing};
use crate::ui_state::{AppLog, ErrorDialog, LogLevel, MAX_VISIBLE_TOASTS, ToastAction, ToastQueue};
use crate::workspace_mgr::{SourceData, WorkspaceState};

pub enum ShellAction {
    OpenFiles,
    OpenModelFolder,
    OpenWorkspace,
    SaveWorkspace,
    ExportScreenshot,
    OpenExportDialog,
    FitWorkspace,
    ZoomBoxToggle,
    HistoryBack,
    HistoryForward,
    Undo,
    Redo,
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
    ShowAbout,
    TogglePerfHud,
    DismissToast(u64),
    ToastViewLog,
    CopyText(String, &'static str),
    ClearLog,
    OpenLogPath,
    CloseErrorDialog,
    RequestRedraw,
    // M4a layer actions
    SelectLayer(String),
    ToggleLayerVisible {
        id: String,
        shift: bool,
    },
    ToggleGroupVisible {
        source_key: String,
    },
    MoveLayer {
        id: String,
        delta: isize,
    },
    ZoomToLayer(String),
    DuplicateLayer(String),
    RemoveLayer(String),
    /// Remove a loaded file/source (all of its layers + GPU resources) from the app;
    /// the file on disk is never touched.
    UnloadSource {
        source_key: String,
    },
    /// Station explorer: select a variable for the currently selected station.
    SelectStationVar {
        source_key: String,
        station_index: usize,
        var_name: String,
    },
    ClearStationSelection,
    AddStationSeriesToPlot,
    // Phase 2d: multi-series comparison plot window
    TogglePlotWindow,
    AddPointSeriesToPlot,
    AddGridSeriesToPlot(GridSeriesRequest),
    AddDerivedLayer {
        source_key: String,
        scalar: String,
    },
    AddGridLayer {
        source_key: String,
        mode: String,
    },
    MoveLayerRelative {
        id: String,
        target_id: String,
        above: bool,
    },
    AddTimeLayer {
        source_key: String,
        var_name: String,
    },
    LocateMissing(String),
    DropMissing(String),
    // M3/M4a Inspector style actions (bound to active layer)
    InspectorSnapshot,
    SetLayerScalar(Option<String>),
    SetLayerColormap(String),
    SetLayerStretch(d3d_core::Stretch),
    SetLayerReverse(bool),
    StyleChanged,
    ResetRange,
    SymmetricRange,
    ZoomInEdges,
    ForceEdgesToggle,
}

/// Drag-and-drop payload for reordering layer rows in the Layers tree.
#[derive(Debug, Clone)]
struct DraggedLayer {
    id: String,
}

fn color32_from_hex(hex: &str) -> Color32 {
    d3d_core::color::hex_to_rgb_u8(hex)
        .map(|[r, g, b]| Color32::from_rgb(r, g, b))
        .unwrap_or(Color32::WHITE)
}

fn layer_polyline_color(ws: &WorkspaceState, layer: &d3d_core::LayerSpec) -> (Color32, String) {
    let idx = ws
        .workspace
        .layers
        .iter()
        .filter(|l| l.kind == LayerKind::Polyline)
        .position(|l| l.id == layer.id)
        .unwrap_or(0);
    let hex = d3d_core::color::polyline_color_hex(&layer.style, idx);
    (color32_from_hex(&hex), hex)
}

/// Small six-dot grip affordance (visual cue that a layer row can be dragged).
fn drag_grip(ui: &mut egui::Ui, palette: Palette) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(9.0, 16.0), egui::Sense::hover());
    let painter = ui.painter();
    let color = if resp.hovered() {
        palette.text_primary
    } else {
        palette.text_disabled
    };
    for dy in [-4.0_f32, 0.0, 4.0] {
        for dx in [-1.8_f32, 1.8] {
            painter.circle_filled(
                egui::pos2(rect.center().x + dx, rect.center().y + dy),
                1.0,
                color,
            );
        }
    }
    resp.on_hover_text("Drag to reorder layer");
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

#[allow(clippy::too_many_arguments)]
pub fn show_toolbar(
    ui: &mut egui::Ui,
    palette: Palette,
    layout: &mut UiLayoutState,
    zoom_box_mode: bool,
    can_undo: bool,
    can_redo: bool,
    plot_open: bool,
    plot_count: usize,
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
                if icon_button(ui, Icon::Open, false, "Open file(s) (Ctrl+O)").clicked() {
                    actions.push(ShellAction::OpenFiles);
                }
                if icon_button(ui, Icon::Fit, false, "Zoom to fit (F)").clicked() {
                    actions.push(ShellAction::FitWorkspace);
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

                ui.menu_button("File", |ui| {
                    if ui.button("Open file(s)… (Ctrl+O)").clicked() {
                        actions.push(ShellAction::OpenFiles);
                        ui.close();
                    }
                    if ui.button("Open model folder… (.mdu)").clicked() {
                        actions.push(ShellAction::OpenModelFolder);
                        ui.close();
                    }
                    if ui.button("Open workspace… (.d3dv.json)").clicked() {
                        actions.push(ShellAction::OpenWorkspace);
                        ui.close();
                    }
                    if ui.button("Save workspace (Ctrl+S)").clicked() {
                        actions.push(ShellAction::SaveWorkspace);
                        ui.close();
                    }
                    if ui.button("Export screenshot PNG… (Ctrl+Shift+S)").clicked() {
                        actions.push(ShellAction::ExportScreenshot);
                        ui.close();
                    }
                    if ui.button("Export animation…").clicked() {
                        actions.push(ShellAction::OpenExportDialog);
                        ui.close();
                    }
                    ui.separator();
                    if ui
                        .add_enabled(can_undo, egui::Button::new("Undo (Ctrl+Z)"))
                        .clicked()
                    {
                        actions.push(ShellAction::Undo);
                        ui.close();
                    }
                    if ui
                        .add_enabled(can_redo, egui::Button::new("Redo (Ctrl+Shift+Z)"))
                        .clicked()
                    {
                        actions.push(ShellAction::Redo);
                        ui.close();
                    }
                });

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
                ui.separator();
                if icon_button(
                    ui,
                    Icon::Plot,
                    plot_open,
                    &format!("Time-series comparison plot ({plot_count} series)"),
                )
                .clicked()
                {
                    actions.push(ShellAction::TogglePlotWindow);
                }
                if plot_count > 0 {
                    ui.label(
                        RichText::new(plot_count.to_string())
                            .monospace()
                            .size(10.5)
                            .color(palette.accent_primary),
                    );
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, Icon::Help, false, "Keyboard shortcuts (?) / F1").clicked() {
                        actions.push(ShellAction::ToggleHelp);
                    }
                    if icon_button(ui, Icon::Info, false, "About d3dview").clicked() {
                        actions.push(ShellAction::ShowAbout);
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
    ui.add(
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
    )
    .clicked()
}

pub fn show_left_panel(
    ui: &mut egui::Ui,
    palette: Palette,
    layout: &mut UiLayoutState,
    ws: &mut WorkspaceState,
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

            if !ws.missing_sources.is_empty() {
                Frame::NONE
                    .fill(palette.bg_elevated)
                    .stroke(Stroke::new(1.0, palette.status_warn))
                    .corner_radius(CornerRadius::same(spacing::RADIUS_SM))
                    .inner_margin(Margin::same(6))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!("{} missing source(s)", ws.missing_sources.len()))
                                .size(11.5)
                                .color(palette.status_warn),
                        );
                        let missing = ws.missing_sources.clone();
                        for m in missing {
                            let name = std::path::Path::new(&m)
                                .file_name()
                                .map(|s| s.to_string_lossy().to_string())
                                .unwrap_or_else(|| m.clone());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(name).size(11.0).color(palette.text_secondary))
                                    .on_hover_text(&m);
                                if ui.small_button("Locate…").clicked() {
                                    actions.push(ShellAction::LocateMissing(m.clone()));
                                }
                                if ui.small_button("Drop").clicked() {
                                    actions.push(ShellAction::DropMissing(m));
                                }
                            });
                        }
                    });
                ui.add_space(6.0);
            }

            match layout.left_tab {
                LeftTab::Layers => {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        let groups = ws.file_groups();
                        if groups.is_empty() {
                            ui.add_space(12.0);
                            ui.label(
                                RichText::new("No layers loaded")
                                    .color(palette.text_secondary)
                                    .size(13.0),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new("Drop a *_net.nc, *_his.nc, .xyz, .pli/.ldb/.geojson, or .d3dv.json onto the window, or press Ctrl+O.")
                                    .color(palette.text_disabled)
                                    .size(11.5),
                            );
                            return;
                        }
                        let shift = ui.input(|i| i.modifiers.shift);
                        for (src_key, layer_ids) in groups {
                            let display_name = ws
                                .sources
                                .get(&src_key)
                                .map(|s| s.display_name.clone())
                                .unwrap_or_else(|| {
                                    std::path::Path::new(&src_key)
                                        .file_name()
                                        .map(|s| s.to_string_lossy().to_string())
                                        .unwrap_or_else(|| src_key.clone())
                                });
                            let mut any_vis = false;
                            for lid in &layer_ids {
                                if ws.workspace.layer(lid).is_some_and(|l| l.visible) {
                                    any_vis = true;
                                }
                            }
                            let collapsed = *ws.collapsed_groups.get(&src_key).unwrap_or(&false);
                            let header = ui
                                .horizontal(|ui| {
                                    let arrow = if collapsed { "▸" } else { "▾" };
                                    if ui
                                        .add(egui::Button::new(arrow).frame(false))
                                        .clicked()
                                    {
                                        ws.collapsed_groups.insert(src_key.clone(), !collapsed);
                                    }
                                    let mut gvis = any_vis;
                                    if ui.checkbox(&mut gvis, "").changed() {
                                        actions.push(ShellAction::ToggleGroupVisible {
                                            source_key: src_key.clone(),
                                        });
                                    }
                                    ui.label(
                                        RichText::new(truncate_str(&display_name, 26))
                                            .strong()
                                            .size(12.0)
                                            .color(palette.text_primary),
                                    )
                                    .on_hover_text(&src_key);
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("✕")
                                                        .size(11.0)
                                                        .color(palette.text_disabled),
                                                )
                                                .frame(false),
                                            )
                                            .on_hover_text(
                                                "Remove file from app (file on disk untouched)",
                                            )
                                            .clicked()
                                        {
                                            actions.push(ShellAction::UnloadSource {
                                                source_key: src_key.clone(),
                                            });
                                        }
                                    });
                                })
                                .response;
                            header.container_context_menu(|ui| {
                                if ui
                                    .button("Remove file from app (disk file untouched)")
                                    .clicked()
                                {
                                    actions.push(ShellAction::UnloadSource {
                                        source_key: src_key.clone(),
                                    });
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button("Zoom to file").clicked() {
                                    if let Some(lid) = layer_ids.first() {
                                        actions.push(ShellAction::ZoomToLayer(lid.clone()));
                                    }
                                    ui.close();
                                }
                            });
                            if collapsed {
                                continue;
                            }
                            for lid in layer_ids {
                                let Some(layer) = ws.workspace.layer(&lid) else {
                                    continue;
                                };
                                let is_active = ws.active_layer_id.as_deref() == Some(lid.as_str());
                                let vis0 = layer.visible;
                                let kind_tag = match layer.kind {
                                    LayerKind::MeshFill => {
                                        if layer.time_axis.is_some() {
                                            "time"
                                        } else {
                                            "fill"
                                        }
                                    }
                                    LayerKind::MeshEdges => "edge",
                                    LayerKind::MeshNodes => "node",
                                    LayerKind::Polyline => match ws.sources.get(&layer.source).map(|s| &s.data) {
                                        Some(SourceData::Overlay { kind_tag, .. }) => kind_tag,
                                        _ => "pli",
                                    },
                                    LayerKind::Stations => "stn",
                                    LayerKind::Points => "pts",
                                };
                                let layer_full_name = layer.name.clone();
                                let row_label = layer_row_label(&layer.name, &display_name);
                                let row_color = if layer.kind == LayerKind::Polyline {
                                    Some(layer_polyline_color(ws, layer))
                                } else {
                                    None
                                };
                                let drag_id = egui::Id::unique(("layer_row_drag", &lid));
                                let is_being_dragged = ui.ctx().is_being_dragged(drag_id);
                                let row_frame = Frame::NONE
                                    .fill(if is_being_dragged {
                                        // Opaque elevated card so the floating drag preview does
                                        // not garble the row text underneath it.
                                        palette.bg_elevated
                                    } else if is_active {
                                        palette.bg_selected
                                    } else {
                                        Color32::TRANSPARENT
                                    })
                                    .stroke(if is_being_dragged {
                                        Stroke::new(1.0, palette.accent_primary)
                                    } else {
                                        Stroke::NONE
                                    })
                                    .corner_radius(CornerRadius::same(spacing::RADIUS_SM))
                                    .inner_margin(Margin::symmetric(4, 2));
                                let lid_for_row = lid.clone();
                                let lid_for_menu = lid.clone();
                                let lid_for_zoom = lid.clone();
                                let drag_src = ui.dnd_drag_source(
                                    drag_id,
                                    DraggedLayer { id: lid.clone() },
                                    |ui| {
                                        row_frame.show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.add_space(2.0);
                                                drag_grip(ui, palette);
                                                let mut vis = vis0;
                                                if ui.checkbox(&mut vis, "").changed() {
                                                    actions.push(ShellAction::ToggleLayerVisible {
                                                        id: lid_for_row.clone(),
                                                        shift,
                                                    });
                                                }
                                                if let Some((swatch_color, hex)) = &row_color {
                                                    let (rect, resp) = ui.allocate_exact_size(
                                                        Vec2::new(14.0, 12.0),
                                                        Sense::hover(),
                                                    );
                                                    if ui.is_rect_visible(rect) {
                                                        ui.painter().line_segment(
                                                            [
                                                                egui::pos2(
                                                                    rect.left() + 1.0,
                                                                    rect.center().y,
                                                                ),
                                                                egui::pos2(
                                                                    rect.right() - 1.0,
                                                                    rect.center().y,
                                                                ),
                                                            ],
                                                            Stroke::new(2.5, *swatch_color),
                                                        );
                                                    }
                                                    resp.on_hover_text(format!(
                                                        "Boundary color {hex} — select layer and edit in Inspector"
                                                    ));
                                                }
                                                let lbl = ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new(&row_label)
                                                                .size(12.0)
                                                                .color(if vis {
                                                                    palette.text_primary
                                                                } else {
                                                                    palette.text_disabled
                                                                }),
                                                        )
                                                        .frame(false),
                                                    )
                                                    .on_hover_text(&layer_full_name);
                                                if lbl.clicked() {
                                                    actions.push(ShellAction::SelectLayer(
                                                        lid_for_row.clone(),
                                                    ));
                                                }
                                                if lbl.double_clicked() {
                                                    actions.push(ShellAction::ZoomToLayer(
                                                        lid_for_row.clone(),
                                                    ));
                                                }
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        if small_icon_button(
                                                            ui,
                                                            Icon::ZoomTo,
                                                            "Zoom to layer (double-click)",
                                                        )
                                                        .clicked()
                                                        {
                                                            actions.push(ShellAction::ZoomToLayer(
                                                                lid_for_zoom.clone(),
                                                            ));
                                                        }
                                                        ui.label(
                                                            RichText::new(kind_tag)
                                                                .size(10.0)
                                                                .color(palette.text_disabled),
                                                        );
                                                    },
                                                );
                                            });
                                        })
                                    },
                                );
                                let row = drag_src.response;
                                // Drop indicator + reorder action (drop above/below target row
                                // depending on which half of the row the pointer is over).
                                let rect = row.rect;
                                let pointer_y = ui
                                    .input(|i| i.pointer.hover_pos().or_else(|| i.pointer.interact_pos()))
                                    .map(|p| p.y);
                                let above = pointer_y.is_none_or(|y| y < rect.center().y);
                                if let Some(payload) = row.dnd_hover_payload::<DraggedLayer>()
                                    && payload.id != lid
                                {
                                    let y = if above { rect.top() } else { rect.bottom() };
                                    ui.painter().line_segment(
                                        [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
                                        Stroke::new(2.0, palette.accent_primary),
                                    );
                                }
                                if let Some(payload) = row.dnd_release_payload::<DraggedLayer>()
                                    && payload.id != lid
                                {
                                    actions.push(ShellAction::MoveLayerRelative {
                                        id: payload.id.clone(),
                                        target_id: lid.clone(),
                                        above,
                                    });
                                }
                                row.container_context_menu(|ui| {
                                    if ui.button("Zoom to layer").clicked() {
                                        actions.push(ShellAction::ZoomToLayer(lid_for_menu.clone()));
                                        ui.close();
                                    }
                                    if ui.button("Move up").clicked() {
                                        actions.push(ShellAction::MoveLayer {
                                            id: lid_for_menu.clone(),
                                            delta: 1,
                                        });
                                        ui.close();
                                    }
                                    if ui.button("Move down").clicked() {
                                        actions.push(ShellAction::MoveLayer {
                                            id: lid_for_menu.clone(),
                                            delta: -1,
                                        });
                                        ui.close();
                                    }
                                    if ui.button("Duplicate").clicked() {
                                        actions.push(ShellAction::DuplicateLayer(lid_for_menu.clone()));
                                        ui.close();
                                    }
                                    ui.separator();
                                    if ui.button("Remove").clicked() {
                                        actions.push(ShellAction::RemoveLayer(lid_for_menu.clone()));
                                        ui.close();
                                    }
                                });
                            }
                            ui.add_space(4.0);
                        }
                    });
                }
                LeftTab::Variables => {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.checkbox(&mut ws.show_all_vars, "Show all NetCDF variables");
                        ui.separator();
                        let mut keys: Vec<String> = ws.sources.keys().cloned().collect();
                        keys.sort();
                        if keys.is_empty() {
                            ui.label(
                                RichText::new("Open a *_net.nc grid or *_his.nc station history to browse variables.")
                                    .color(palette.text_disabled)
                                    .size(11.5),
                            );
                            return;
                        }
                        for key in keys {
                            let Some(src) = ws.sources.get(&key) else {
                                continue;
                            };
                            let (info, map_summary, node_z_f32) = match &src.data {
                                SourceData::Mesh {
                                    info,
                                    map_summary,
                                    node_z_f32,
                                    ..
                                } => (info, map_summary, node_z_f32),
                                SourceData::Stations { summary, .. } => {
                                    ui.collapsing(&src.display_name, |ui| {
                                        let nt = summary
                                            .time
                                            .as_ref()
                                            .map(|t| t.len())
                                            .unwrap_or(0);
                                        ui.label(
                                            RichText::new(format!(
                                                "Station history · {} station(s), {nt} timestep(s)",
                                                summary.stations.len()
                                            ))
                                            .size(11.0)
                                            .color(palette.accent_primary),
                                        );
                                        for st in &summary.stations {
                                            ui.label(
                                                RichText::new(format!(
                                                    "● {} ({:.4}, {:.4})",
                                                    st.name, st.x, st.y
                                                ))
                                                .monospace()
                                                .size(11.0),
                                            );
                                        }
                                        for (title, list) in [
                                            ("Station variables", &summary.station_variables),
                                            ("Static", &summary.static_variables),
                                            ("Model-wide", &summary.global_variables),
                                        ] {
                                            if list.is_empty() {
                                                continue;
                                            }
                                            ui.separator();
                                            ui.label(
                                                RichText::new(format!("{title} ({})", list.len()))
                                                    .size(11.0)
                                                    .color(palette.text_secondary),
                                            );
                                            for v in list {
                                                let u = if v.units.is_empty() {
                                                    String::new()
                                                } else {
                                                    format!(", {}", v.units)
                                                };
                                                ui.label(
                                                    RichText::new(format!("{} ({u})", v.name))
                                                        .monospace()
                                                        .size(11.0),
                                                );
                                            }
                                        }
                                    });
                                    continue;
                                }
                                _ => continue,
                            };
                            ui.collapsing(&src.display_name, |ui| {
                                if let Some(ms) = map_summary.as_ref() {
                                    let tvars: Vec<_> = ms
                                        .variables
                                        .iter()
                                        .filter(|v| v.is_time_varying)
                                        .collect();
                                    if !tvars.is_empty() {
                                        let nt = ms.time.as_ref().map(|t| t.len()).unwrap_or(0);
                                        ui.label(
                                            RichText::new(format!("Time-varying ({nt} steps)"))
                                                .size(11.0)
                                                .color(palette.accent_primary),
                                        );
                                        for v in tvars {
                                            ui.horizontal(|ui| {
                                                let u = if v.units.is_empty() {
                                                    String::new()
                                                } else {
                                                    format!(", {}", v.units)
                                                };
                                                ui.label(
                                                    RichText::new(format!(
                                                        "{} ({}{u})",
                                                        v.name, v.location
                                                    ))
                                                    .size(12.0),
                                                );
                                                if ui.small_button("+ Add").clicked() {
                                                    actions.push(ShellAction::AddTimeLayer {
                                                        source_key: key.clone(),
                                                        var_name: v.name.clone(),
                                                    });
                                                }
                                            });
                                        }
                                        ui.separator();
                                    }
                                }
                                ui.label(
                                    RichText::new("Addable layers")
                                        .size(11.0)
                                        .color(palette.text_secondary),
                                );
                                for (mode, label) in [
                                    ("flat", "Grid (flat fill + edges)"),
                                    ("edges", "Grid edges (lines)"),
                                    ("nodes", "Grid nodes (points)"),
                                ] {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(label).size(12.0));
                                        if ui.small_button("+ Add").clicked() {
                                            actions.push(ShellAction::AddGridLayer {
                                                source_key: key.clone(),
                                                mode: mode.into(),
                                            });
                                        }
                                    });
                                }
                                ui.separator();
                                let has_valid_z = node_z_f32
                                    .as_deref()
                                    .is_some_and(|vals| vals.iter().any(|v| v.is_finite()));
                                if has_valid_z {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("z (node, m)").size(12.0));
                                        if ui.small_button("+ Add").clicked() {
                                            actions.push(ShellAction::AddDerivedLayer {
                                                source_key: key.clone(),
                                                scalar: "z".into(),
                                            });
                                        }
                                    });
                                }
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("area (face, m²)").size(12.0));
                                    if ui.small_button("+ Add").clicked() {
                                        actions.push(ShellAction::AddDerivedLayer {
                                            source_key: key.clone(),
                                            scalar: "area".into(),
                                        });
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("edge_length (edge, m)").size(12.0));
                                    if ui.small_button("+ Add").clicked() {
                                        actions.push(ShellAction::AddDerivedLayer {
                                            source_key: key.clone(),
                                            scalar: "edge_length".into(),
                                        });
                                    }
                                });
                                if let Some(ds) = info.as_ref() {
                                    ui.separator();
                                    ui.label(
                                        RichText::new("Dataset variables")
                                            .size(11.0)
                                            .color(palette.text_secondary),
                                    );
                                    for v in &ds.variables {
                                        if !ws.show_all_vars && v.classification != VariableClass::Data {
                                            continue;
                                        }
                                        let cls = match v.classification {
                                            VariableClass::Data => "data",
                                            VariableClass::Aux => "aux",
                                            VariableClass::Index => "idx",
                                            VariableClass::GridMapping => "crs",
                                        };
                                        ui.label(
                                            RichText::new(format!("{} [{}]", v.name, cls))
                                                .monospace()
                                                .size(11.0)
                                                .color(if v.classification == VariableClass::Data {
                                                    palette.text_primary
                                                } else {
                                                    palette.text_disabled
                                                }),
                                        );
                                    }
                                }
                            });
                        }
                    });
                }
            }
        });
    layout.left_width = resp
        .response
        .rect
        .width()
        .clamp(spacing::LEFT_MIN, spacing::LEFT_MAX);
}

#[allow(clippy::too_many_arguments)]
pub fn show_right_panel(
    ui: &mut egui::Ui,
    palette: Palette,
    layout: &mut UiLayoutState,
    report: &AdapterReport,
    active_layer: Option<&mut LayerSpec>,
    has_z: bool,
    force_edges: &mut bool,
    stats: Option<&MeshStats>,
    stats_loading: bool,
    load_ms: Option<f64>,
    point_series: Option<&PointSeries>,
    station_ui: &mut StationUiState,
    current_time_idx: usize,
    n_time_steps: usize,
    selected_point: Option<&str>,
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
                if tab_button(
                    ui,
                    palette,
                    layout.right_tab == RightTab::Station,
                    "Station",
                ) {
                    layout.right_tab = RightTab::Station;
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
                    let Some(layer) = active_layer else {
                        ui.add_space(12.0);
                        ui.label(
                            RichText::new("No active layer")
                                .color(palette.text_secondary)
                                .size(13.0),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("Select a layer or open a *_net.nc grid to style it.")
                                .color(palette.text_disabled)
                                .size(11.5),
                        );
                        ui.add_space(12.0);
                        ui.separator();
                        ui.label(RichText::new(&report.name).size(12.0));
                        ui.label(
                            RichText::new(format!("{} · {}", report.backend, report.device_type))
                                .color(palette.text_secondary)
                                .size(11.5),
                        );
                        return;
                    };
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.label(
                            RichText::new(&layer.name)
                                .strong()
                                .size(12.5)
                                .color(palette.text_primary),
                        );
                        ui.horizontal(|ui| {
                            if ui
                                .small_button("Zoom to layer")
                                .on_hover_text(
                                    "Fit the map to this layer's extent (also: per-row zoom icon / double-click)",
                                )
                                .clicked()
                            {
                                actions.push(ShellAction::ZoomToLayer(layer.id.clone()));
                            }
                        });
                        if let Some(sp) = selected_point {
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("Selected point")
                                    .size(11.5)
                                    .color(palette.text_secondary),
                            );
                            ui.label(
                                RichText::new(sp)
                                    .monospace()
                                    .size(11.5)
                                    .color(palette.text_primary),
                            );
                        }
                        ui.add_space(6.0);
                        if layer.kind == LayerKind::Polyline {
                            let hex0 = d3d_core::color::polyline_color_hex(&layer.style, 0);
                            ui.label(
                                RichText::new("Line color")
                                    .size(11.5)
                                    .color(palette.text_secondary),
                            );
                            let mut c = color32_from_hex(&hex0);
                            let mut changed_hex: Option<String> = None;
                            ui.horizontal(|ui| {
                                let resp = ui.color_edit_button_srgba(&mut c);
                                let new_hex =
                                    format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b());
                                ui.label(
                                    RichText::new(&new_hex)
                                        .monospace()
                                        .size(11.0)
                                        .color(palette.text_primary),
                                );
                                if resp.changed() {
                                    changed_hex = Some(new_hex);
                                }
                            });
                            if let Some(hex) = changed_hex
                                && !hex.eq_ignore_ascii_case(&hex0)
                            {
                                actions.push(ShellAction::InspectorSnapshot);
                                layer.style.color = Some(hex);
                                actions.push(ShellAction::StyleChanged);
                            }
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                for preset in d3d_core::color::POLYLINE_PALETTE {
                                    let pc = color32_from_hex(preset);
                                    let (rect, resp) = ui.allocate_exact_size(
                                        Vec2::splat(16.0),
                                        Sense::click(),
                                    );
                                    ui.painter().rect_filled(rect, CornerRadius::same(3), pc);
                                    let stroke = if hex0.eq_ignore_ascii_case(preset) {
                                        Stroke::new(2.0, palette.text_primary)
                                    } else if resp.hovered() {
                                        Stroke::new(1.0, palette.text_primary)
                                    } else {
                                        Stroke::new(1.0, palette.border_strong)
                                    };
                                    ui.painter().rect_stroke(
                                        rect,
                                        CornerRadius::same(3),
                                        stroke,
                                        egui::StrokeKind::Inside,
                                    );
                                    let resp = resp.on_hover_text(*preset);
                                    if resp.clicked() {
                                        actions.push(ShellAction::InspectorSnapshot);
                                        layer.style.color = Some((*preset).to_string());
                                        actions.push(ShellAction::StyleChanged);
                                    }
                                }
                            });
                            ui.add_space(6.0);
                        }
                        if matches!(
                            layer.kind,
                            LayerKind::MeshFill | LayerKind::MeshEdges | LayerKind::Points
                        ) {
                            ui.label(
                                RichText::new("Scalar field")
                                    .size(11.5)
                                    .color(palette.text_secondary),
                            );
                            let is_points = layer.kind == LayerKind::Points;
                            let cur_s = if is_points {
                                "z"
                            } else {
                                layer.scalar.as_deref().unwrap_or("")
                            };
                            let cur_label: String = if is_points {
                                "z (point, m)".into()
                            } else {
                                match cur_s {
                                    "" => "Flat / solid".into(),
                                    "z" | "mesh2d_node_z" => "z (node, m)".into(),
                                    "area" => "area (face, m²)".into(),
                                    "edge_length" => "edge_length (edge, m)".into(),
                                    other => format!("{other} (map variable)"),
                                }
                            };
                            if is_points {
                                ui.label(
                                    RichText::new(cur_label)
                                        .monospace()
                                        .size(12.0)
                                        .color(palette.text_primary),
                                );
                            } else {
                                egui::ComboBox::from_id_salt("scalar_choice")
                                    .selected_text(cur_label)
                                    .width(220.0)
                                    .show_ui(ui, |ui| {
                                        if has_z
                                            && ui
                                                .selectable_label(cur_s == "z", "z (node, m)")
                                                .clicked()
                                        {
                                            actions.push(ShellAction::SetLayerScalar(Some(
                                                "z".into(),
                                            )));
                                        }
                                        if ui
                                            .selectable_label(cur_s == "area", "area (face, m²)")
                                            .clicked()
                                        {
                                            actions.push(ShellAction::SetLayerScalar(Some(
                                                "area".into(),
                                            )));
                                        }
                                        if ui
                                            .selectable_label(
                                                cur_s == "edge_length",
                                                "edge_length (edge, m)",
                                            )
                                            .clicked()
                                        {
                                            actions.push(ShellAction::SetLayerScalar(Some(
                                                "edge_length".into(),
                                            )));
                                        }
                                        if ui
                                            .selectable_label(cur_s.is_empty(), "Flat / solid")
                                            .clicked()
                                        {
                                            actions.push(ShellAction::SetLayerScalar(None));
                                        }
                                    });
                            }

                            if !cur_s.is_empty() {
                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new("Colormap")
                                        .size(11.5)
                                        .color(palette.text_secondary),
                                );
                                let cur_cm = d3d_render::Colormap::parse(&layer.style.colormap)
                                    .unwrap_or(d3d_render::Colormap::Bathymetry);
                                egui::ComboBox::from_id_salt("colormap_choice")
                                    .selected_text(cur_cm.label())
                                    .width(220.0)
                                    .show_ui(ui, |ui| {
                                        for cm in d3d_render::Colormap::ALL {
                                            if ui
                                                .selectable_label(cur_cm == cm, cm.label())
                                                .clicked()
                                            {
                                                actions.push(ShellAction::SetLayerColormap(
                                                    cm.id().into(),
                                                ));
                                            }
                                        }
                                    });
                                let mut rev = layer.style.reverse;
                                if ui.checkbox(&mut rev, "Reverse colormap").changed() {
                                    actions.push(ShellAction::SetLayerReverse(rev));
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
                                            .selectable_label(layer.style.stretch == s, lbl)
                                            .clicked()
                                        {
                                            actions.push(ShellAction::SetLayerStretch(s));
                                        }
                                    }
                                });

                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new("Range")
                                        .size(11.5)
                                        .color(palette.text_secondary),
                                );
                                let mut rmin = layer.style.range_min.unwrap_or(-10.0);
                                let mut rmax = layer.style.range_max.unwrap_or(2.0);
                                let mut range_changed = false;
                                ui.horizontal(|ui| {
                                    if ui
                                        .add(
                                            egui::DragValue::new(&mut rmin)
                                                .speed(0.1)
                                                .prefix("min "),
                                        )
                                        .changed()
                                    {
                                        range_changed = true;
                                    }
                                    if ui
                                        .add(
                                            egui::DragValue::new(&mut rmax)
                                                .speed(0.1)
                                                .prefix("max "),
                                        )
                                        .changed()
                                    {
                                        range_changed = true;
                                    }
                                });
                                if range_changed {
                                    actions.push(ShellAction::InspectorSnapshot);
                                    layer.style.range_min = Some(rmin);
                                    layer.style.range_max = Some(rmax);
                                    actions.push(ShellAction::StyleChanged);
                                }
                                ui.horizontal(|ui| {
                                    if ui.small_button("Reset (p2–p98)").clicked() {
                                        actions.push(ShellAction::ResetRange);
                                    }
                                    if ui.small_button("Sym 0").clicked() {
                                        actions.push(ShellAction::SymmetricRange);
                                    }
                                });
                                ui.add_space(6.0);
                                let mut clip = layer.style.clip;
                                if ui
                                    .checkbox(&mut clip, "Clip out-of-range values")
                                    .on_hover_text("Clamp values outside the range to the colormap ends")
                                    .changed()
                                {
                                    actions.push(ShellAction::InspectorSnapshot);
                                    layer.style.clip = clip;
                                    actions.push(ShellAction::StyleChanged);
                                }
                                let mut nan = layer.style.show_nan_swatch;
                                if ui
                                    .checkbox(&mut nan, "Show NaN swatch")
                                    .on_hover_text("Show the missing/NaN color swatch on the colorbar")
                                    .changed()
                                {
                                    actions.push(ShellAction::InspectorSnapshot);
                                    layer.style.show_nan_swatch = nan;
                                    actions.push(ShellAction::StyleChanged);
                                }
                            }
                        }

                        ui.add_space(8.0);
                        let mut op = layer.style.opacity;
                        if ui
                            .add(egui::Slider::new(&mut op, 0.05..=1.0).text("Opacity"))
                            .changed()
                        {
                            actions.push(ShellAction::InspectorSnapshot);
                            layer.style.opacity = op;
                            actions.push(ShellAction::StyleChanged);
                        }
                        if layer.kind != LayerKind::Points {
                            let mut ew = layer.style.edge_width;
                            if ui
                                .add(egui::Slider::new(&mut ew, 0.25..=4.0).text("Edge width"))
                                .changed()
                            {
                                actions.push(ShellAction::InspectorSnapshot);
                                layer.style.edge_width = ew;
                                actions.push(ShellAction::StyleChanged);
                            }
                        }
                        let mut ps = layer.style.point_size;
                        let (ps_label, ps_range) = if layer.kind == LayerKind::Points {
                            ("Point size (px)", 1.0..=16.0)
                        } else {
                            ("Node size", 1.0..=8.0)
                        };
                        if ui
                            .add(egui::Slider::new(&mut ps, ps_range).text(ps_label))
                            .changed()
                        {
                            actions.push(ShellAction::InspectorSnapshot);
                            layer.style.point_size = ps;
                            actions.push(ShellAction::StyleChanged);
                        }
                        ui.add_space(6.0);
                        if ui.checkbox(force_edges, "Bypass edge LOD").changed() {
                            actions.push(ShellAction::StyleChanged);
                        }
                        ui.add_space(12.0);
                        ui.separator();
                        ui.label(
                            RichText::new(format!("{} [{}]", report.name, report.backend))
                                .color(palette.text_secondary)
                                .size(11.0),
                        );
                    });
                }
                RightTab::Station => {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        show_station_panel(ui, palette, station_ui, actions);
                    });
                }
                RightTab::Statistics => {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        if stats_loading {
                            ui.spinner();
                            ui.label(
                                RichText::new("Computing mesh statistics…")
                                    .color(palette.text_secondary)
                                    .size(12.0),
                            );
                            return;
                        }
                        let Some(st) = stats else {
                            ui.add_space(12.0);
                            ui.label(
                                RichText::new("No dataset statistics yet")
                                    .color(palette.text_secondary)
                                    .size(13.0),
                            );
                            return;
                        };
                        ui.label(RichText::new("Topology").strong().size(12.0));
                        stat_row(ui, palette, "Nodes", &st.node_count.to_string());
                        stat_row(ui, palette, "Faces", &st.face_count.to_string());
                        stat_row(ui, palette, "Edges", &st.edge_count.to_string());
                        for (k, v) in &st.face_size_histogram {
                            stat_row(ui, palette, &format!("{k}-node faces"), &v.to_string());
                        }
                        stat_row(ui, palette, "CRS", &st.crs.label());
                        if let Some(ms) = load_ms {
                            stat_row(ui, palette, "Load time", &format!("{ms:.0} ms"));
                        }
                        if let Some(z) = &st.z {
                            ui.add_space(6.0);
                            ui.separator();
                            ui.label(RichText::new("Elevation z (m)").strong().size(12.0));
                            stat_row(
                                ui,
                                palette,
                                "Min / Max",
                                &format!("{:.2} / {:.2}", z.min, z.max),
                            );
                            stat_row(ui, palette, "Median", &format!("{:.2}", z.median));
                            stat_row(
                                ui,
                                palette,
                                "p5 / p95",
                                &format!("{:.2} / {:.2}", z.p5, z.p95),
                            );
                            stat_row(ui, palette, "Mean", &format!("{:.2}", z.mean));
                            stat_row(ui, palette, "Missing / NaN", &st.z_missing.to_string());
                        }
                        ui.add_space(6.0);
                        ui.separator();
                        ui.label(RichText::new("Edge length (m)").strong().size(12.0));
                        stat_row(
                            ui,
                            palette,
                            "Min / Med",
                            &format!("{:.1} / {:.1}", st.edge_length.min, st.edge_length.median),
                        );
                        stat_row(
                            ui,
                            palette,
                            "p95 / Max",
                            &format!("{:.1} / {:.1}", st.edge_length.p95, st.edge_length.max),
                        );
                        ui.add_space(6.0);
                        ui.separator();
                        ui.label(RichText::new("Geodesic area").strong().size(12.0));
                        stat_row(
                            ui,
                            palette,
                            "Total",
                            &format!("{:.2} km²", st.total_face_area_m2 / 1e6),
                        );
                        ui.add_space(6.0);
                        show_point_series_card(
                            ui,
                            palette,
                            point_series,
                            current_time_idx,
                            n_time_steps,
                            actions,
                        );
                    });
                }
            }
        });
    layout.right_width = resp
        .response
        .rect
        .width()
        .clamp(spacing::RIGHT_MIN, spacing::RIGHT_MAX);
}

fn stat_row(ui: &mut egui::Ui, palette: Palette, label: &str, val: &str) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(label)
                .size(11.5)
                .color(palette.text_secondary),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(val)
                    .monospace()
                    .size(11.5)
                    .color(palette.text_primary),
            );
        });
    });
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
                    if ui
                        .small_button("Open log file")
                        .on_hover_text(
                            "Open the log file in the system viewer (copies path if no viewer)",
                        )
                        .clicked()
                    {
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

/// Reserved Phase 2 time-bar slot (`task117` / `task120`), superseded by `time_bar::show_time_bar`.
#[allow(dead_code)]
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
    pub crs_short: &'a str,
    pub loading: Option<(&'a str, f32)>,
    pub stepped_down: bool,
    pub gpu_mb: f64,
    pub cached_meshes: usize,
}

/// Status bar layout with explicit clipping/short labels so left and right sides never overlap.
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
                ui.spacing_mut().item_spacing.x = 8.0;
                // Left side: loading progress OR compact Ready text
                if let Some((stage, frac)) = info.loading {
                    ui.add(
                        egui::ProgressBar::new(frac.clamp(0.0, 1.0))
                            .desired_width(130.0)
                            .text(format!("{stage} {:>3.0}%", frac * 100.0)),
                    );
                    if ui.small_button("Cancel").clicked() {
                        actions.push(ShellAction::CancelLoad);
                    }
                } else {
                    let ready_text = if info.open_count == 0 {
                        "Ready".to_string()
                    } else {
                        format!("{} file(s)", info.open_count)
                    };
                    ui.label(
                        RichText::new(ready_text)
                            .size(11.5)
                            .color(palette.text_secondary),
                    );
                }
                if !info.crs_short.is_empty() {
                    ui.separator();
                    ui.label(
                        RichText::new(info.crs_short)
                            .size(11.5)
                            .color(palette.text_secondary),
                    );
                }

                // Right side: adapt to the available width so labels never overlap the
                // left side when the window is narrow/tiled.
                let width = ui.available_width();
                let show_ppp = width >= 700.0;
                let show_gpu = width >= 400.0;
                let cursor_chars = if width >= 700.0 {
                    34
                } else if width >= 520.0 {
                    22
                } else if width >= 400.0 {
                    14
                } else {
                    10
                };
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if show_ppp {
                        ui.label(
                            RichText::new(format!("ppp {:.2}", info.ppp))
                                .size(11.0)
                                .color(palette.text_disabled),
                        );
                        ui.separator();
                    }
                    if show_gpu {
                        let gpu_text = if width >= 620.0 {
                            format!(
                                "{} ({}){}",
                                short_gpu_name(&info.report.name),
                                quality_label(layout.quality),
                                if info.gpu_mb > 0.05 {
                                    format!(" · {:.0} MB/{}", info.gpu_mb, info.cached_meshes)
                                } else {
                                    String::new()
                                }
                            )
                        } else {
                            format!(
                                "{} ({})",
                                short_gpu_name(&info.report.name),
                                quality_label(layout.quality)
                            )
                        };
                        ui.label(
                            RichText::new(gpu_text)
                                .size(11.0)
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
                            dot_resp.on_hover_text("Auto quality stepped down to hold 60 fps");
                        }
                        ui.separator();
                    }
                    ui.label(
                        RichText::new(truncate_str(info.cursor_text, cursor_chars))
                            .monospace()
                            .size(11.0)
                            .color(palette.text_secondary),
                    );
                });
            });
        });
}

fn short_gpu_name(name: &str) -> String {
    let trimmed = name
        .replace("NVIDIA GeForce ", "")
        .replace("Intel(R) UHD Graphics ", "UHD ")
        .replace("Intel(R) ", "");
    truncate_str(&trimmed, 18)
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() > max_chars {
        format!(
            "{}…",
            s.chars()
                .take(max_chars.saturating_sub(1))
                .collect::<String>()
        )
    } else {
        s.to_string()
    }
}

/// Row label inside a file group: the group header already names the source file, so show
/// only the distinguishing layer suffix (e.g. "grid edges", "grid fill + edges", "mesh2d_s1")
/// instead of truncating the repeated file name away.
fn layer_row_label(name: &str, display_name: &str) -> String {
    let trimmed = name.trim();
    let rest = trimmed.strip_prefix(display_name).unwrap_or(trimmed).trim();
    let rest = rest.trim_start_matches(['—', '-', '·', ':']).trim();
    let rest = rest.trim_matches('(').trim_matches(')').trim();
    let label = if rest.is_empty() { trimmed } else { rest };
    truncate_str(label, 22)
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
                            RichText::new(
                                "Supports FM UGRID *_net.nc, *_his.nc stations, .xyz bathymetry, .pli/.ldb/.geojson & .d3dv.json",
                            )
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
                                actions.push(ShellAction::OpenFiles);
                            }
                            if ui
                                .add(
                                    egui::Button::new("Open Workspace")
                                        .min_size(Vec2::new(132.0, spacing::PRIMARY_H)),
                                )
                                .clicked()
                            {
                                actions.push(ShellAction::OpenWorkspace);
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
                            let (rect, row_resp) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 28.0),
                                egui::Sense::click(),
                            );
                            let hovered = ui.rect_contains_pointer(rect);
                            if hovered {
                                let fill = if row_resp.is_pointer_button_down_on() {
                                    palette.bg_selected
                                } else {
                                    palette.bg_hover
                                };
                                ui.painter().rect_filled(
                                    rect,
                                    CornerRadius::same(spacing::RADIUS_SM),
                                    fill,
                                );
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            // Reserve the right edge for the remove button (and optional
                            // "missing" tag), keeping the filename text clear of them.
                            let close_rect = egui::Rect::from_center_size(
                                egui::pos2(rect.right() - 16.0, rect.center().y),
                                Vec2::splat(20.0),
                            );
                            let close_clicked = {
                                let mut close_ui = ui.new_child(
                                    egui::UiBuilder::new()
                                        .max_rect(close_rect)
                                        .layout(Layout::left_to_right(Align::Center)),
                                );
                                close_button(&mut close_ui, "Remove from recent").clicked()
                            };
                            let mut text_right = close_rect.left() - 8.0;
                            if !exists {
                                ui.painter().text(
                                    egui::pos2(text_right, rect.center().y),
                                    Align2::RIGHT_CENTER,
                                    "missing",
                                    egui::FontId::proportional(11.0),
                                    palette.status_warn,
                                );
                                text_right -= 52.0;
                            }
                            let max_chars = (((text_right - rect.left() - 10.0) / 6.8)
                                .floor()
                                .max(8.0)) as usize;
                            let shown = truncate_str(&name, max_chars);
                            ui.painter().text(
                                egui::pos2(rect.left() + 8.0, rect.center().y),
                                Align2::LEFT_CENTER,
                                shown,
                                egui::FontId::proportional(12.5),
                                if exists {
                                    palette.text_primary
                                } else {
                                    palette.text_disabled
                                },
                            );
                            let row_resp = row_resp.on_hover_text(path);
                            if close_clicked {
                                actions.push(ShellAction::RemoveRecent(path.clone()));
                            } else if row_resp.clicked() {
                                actions.push(ShellAction::OpenRecent(path.clone()));
                            }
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
                        ("Ctrl+O", "Open file(s) or workspace"),
                        ("Ctrl+S", "Save workspace (.d3dv.json)"),
                        ("Ctrl+Shift+S", "Export screenshot PNG"),
                        ("Ctrl+Z / Ctrl+Shift+Z", "Undo / Redo layer edits"),
                        ("F", "Zoom to fit"),
                        ("Shift+drag", "Zoom box"),
                        ("Alt+← / Alt+→", "View history Back / Forward"),
                        ("L", "Toggle Layers / Variables panel"),
                        ("P", "Toggle Inspector / Statistics panel"),
                        ("Tab", "Canvas-only mode"),
                        ("Esc", "Close dialog / clear selection / cancel"),
                        ("F1 / ?", "Show this shortcut sheet"),
                        ("F3", "Toggle Perf HUD"),
                        ("Double-click layer", "Zoom to layer"),
                        ("Inspector", "Zoom to layer (active layer)"),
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
                RichText::new("Time-varying map playback (Phase 2)")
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
                                .color(palette.accent_primary),
                        );
                        ui.label(RichText::new(d).size(12.0).color(palette.text_primary));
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
