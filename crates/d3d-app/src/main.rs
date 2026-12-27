//! `d3dview` — M0 GUI canvas spike: offscreen wgpu MSAA texture displayed through a
//! native egui texture, fixed collapsible SidePanel/TopBottomPanel sanity check.

use std::sync::Arc;
use std::time::{Duration, Instant};

use d3d_core::logging;
use d3d_render::adapter::adapter_report;
use d3d_render::target::{OffscreenTarget, TARGET_FORMAT, render_only};
use d3d_render::text::load_inter_font;
use d3d_render::{AdapterReport, TextRenderer};
use eframe::egui;
use eframe::egui_wgpu;

const TRI_WGSL: &str = r#"
@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-0.55, -0.45),
        vec2<f32>(0.55, -0.45),
        vec2<f32>(0.0, 0.55)
    );
    return vec4<f32>(pos[idx], 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    // Simple gradient so MSAA edges are visible in screenshots.
    let g = clamp(p.y / 800.0, 0.0, 1.0);
    return vec4<f32>(0.15 + 0.25 * (1.0 - g), 0.45 + 0.25 * g, 0.70, 1.0);
}
"#;

struct D3dApp {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Arc<egui::mutex::RwLock<egui_wgpu::Renderer>>,
    report: AdapterReport,
    target1: OffscreenTarget,
    target4: OffscreenTarget,
    applied_msaa4: bool,
    texture_id: egui::TextureId,
    text1: TextRenderer,
    text4: TextRenderer,
    tri1: wgpu::RenderPipeline,
    tri4: wgpu::RenderPipeline,
    use_msaa4: bool,
    needs_render: bool,
    show_left: bool,
    show_right: bool,
    offscreen_renders: u64,
    target_resizes: u64,
    // optional smoke/bench drivers
    smoke_start: Option<Instant>,
    smoke_secs: Option<f32>,
    bench_frames: Option<u32>,
    bench_last: Option<Instant>,
    bench_times: Vec<f64>,
    bench_done: bool,
}

fn make_tri_pipeline(device: &wgpu::Device, sample_count: u32) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("spike-tri-shader"),
        source: wgpu::ShaderSource::Wgsl(TRI_WGSL.into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("spike-tri-pipeline"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: sample_count,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: TARGET_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

impl D3dApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        // Shared Inter TTF bytes (same static as d3d-render's renderer-owned glyph layer).
        let mut fonts = egui::FontDefinitions::default();
        fonts.font_data.insert(
            "inter".to_owned(),
            Arc::new(egui::FontData::from_static(d3d_core::INTER_REGULAR)),
        );
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "inter".to_owned());
        fonts
            .families
            .entry(egui::FontFamily::Monospace)
            .or_default()
            .push("inter".to_owned());
        cc.egui_ctx.set_fonts(fonts);
        cc.egui_ctx.set_visuals(egui::Visuals::dark());

        let rs = cc
            .wgpu_render_state
            .as_ref()
            .ok_or("eframe wgpu render state unavailable")?;
        let device = rs.device.clone();
        let queue = rs.queue.clone();
        let renderer = rs.renderer.clone();
        let report = adapter_report(&rs.adapter);
        tracing::info!("d3dview wgpu adapter: {} [{}]", report.name, report.backend);

        // Preallocate both 1× and 4× targets; both are resized together only on real canvas
        // resize, never on an MSAA toggle. Start tiny; the first UI frame sizes them.
        let target1 = OffscreenTarget::new(&device, 16, 16, 1);
        let target4 = OffscreenTarget::new(&device, 16, 16, 4);
        let texture_id = renderer.write().register_native_texture(
            &device,
            target1.final_view(),
            wgpu::FilterMode::Linear,
        );
        let font = load_inter_font();
        let text1 = TextRenderer::new_for_target(&device, 1, font.clone());
        let text4 = TextRenderer::new_for_target(&device, 4, font);
        let tri1 = make_tri_pipeline(&device, 1);
        let tri4 = make_tri_pipeline(&device, 4);

        let smoke_secs = std::env::var("D3D_SMOKE_SECS")
            .ok()
            .and_then(|v| v.parse().ok());
        let bench_frames = std::env::var("D3D_BENCH_FRAMES")
            .ok()
            .and_then(|v| v.parse().ok());
        Ok(Self {
            device,
            queue,
            renderer,
            report,
            target1,
            target4,
            applied_msaa4: false,
            texture_id,
            text1,
            text4,
            tri1,
            tri4,
            use_msaa4: false,
            needs_render: true,
            show_left: true,
            show_right: true,
            offscreen_renders: 0,
            target_resizes: 0,
            smoke_start: Some(Instant::now()),
            smoke_secs,
            bench_frames,
            bench_last: None,
            bench_times: Vec::new(),
            bench_done: false,
        })
    }

    fn active_target(&self) -> &OffscreenTarget {
        if self.use_msaa4 {
            &self.target4
        } else {
            &self.target1
        }
    }

    fn render_canvas(&mut self) {
        let target = self.active_target();
        let msaa = target.sample_count;
        let text = if msaa == 4 { &self.text4 } else { &self.text1 };
        let tri = if msaa == 4 { &self.tri4 } else { &self.tri1 };
        let w = target.width;
        let h = target.height;
        let clear = wgpu::Color {
            r: 0.045,
            g: 0.055,
            b: 0.075,
            a: 1.0,
        };
        let line1 = "d3dview — offscreen wgpu canvas";
        let line2 = format!(
            "{} · {} · {}× MSAA · target {}×{} px",
            self.report.name, self.report.backend, msaa, w, h
        );
        let line3 = "preallocated 1×/4× MSAA targets · no egui callback";
        let res = render_only(&self.device, &self.queue, target, clear, |pass| {
            pass.set_pipeline(tri);
            pass.draw(0..3, 0..1);
            text.draw_text(
                &self.device,
                &self.queue,
                pass,
                line1,
                28.0,
                24.0,
                26.0,
                [235, 238, 242],
                w,
                h,
            );
            text.draw_text(
                &self.device,
                &self.queue,
                pass,
                &line2,
                28.0,
                66.0,
                18.0,
                [150, 200, 230],
                w,
                h,
            );
            text.draw_text(
                &self.device,
                &self.queue,
                pass,
                line3,
                28.0,
                96.0,
                16.0,
                [175, 182, 192],
                w,
                h,
            );
        });
        if let Err(e) = res {
            tracing::error!("render_only failed: {e}");
        }
        self.offscreen_renders += 1;
        tracing::info!(
            "offscreen render #{} target={}x{} msaa={}x",
            self.offscreen_renders,
            w,
            h,
            msaa
        );
    }
}

impl eframe::App for D3dApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();

        // Keyboard toggles for panel sanity (never steal keys while typing).
        let typing = ctx.egui_wants_keyboard_input();
        let (toggle_left, toggle_right) = ctx.input(|i| {
            (
                !typing && i.key_pressed(egui::Key::L),
                !typing && i.key_pressed(egui::Key::P),
            )
        });
        if toggle_left {
            self.show_left = !self.show_left;
        }
        if toggle_right {
            self.show_right = !self.show_right;
        }

        egui::Panel::top("toolbar").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("d3dview");
                ui.separator();
                ui.label(format!("{} [{}]", self.report.name, self.report.backend));
                ui.separator();
                ui.checkbox(&mut self.show_left, "Layers (L)");
                ui.checkbox(&mut self.show_right, "Inspector (P)");
                if ui.checkbox(&mut self.use_msaa4, "MSAA 4×").changed() {
                    self.needs_render = true;
                }
            });
        });

        if self.show_left {
            egui::Panel::left("left_panel")
                .resizable(true)
                .default_size(280.0)
                .show(ui, |ui| {
                    ui.heading("Adapter");
                    ui.label(&self.report.name);
                    ui.label(format!("backend: {}", self.report.backend));
                    ui.label(format!("type: {}", self.report.device_type));
                    ui.label(format!("driver: {}", self.report.driver));
                    ui.separator();
                    ui.collapsing("Panel sanity check", |ui| {
                        ui.label("Fixed collapsible SidePanel + TopBottomPanel, resizable splitter, no egui_dock/egui_tiles.");
                    });
                    ui.separator();
                    ui.label(format!("offscreen renders: {}", self.offscreen_renders));
                    ui.label(format!("target resizes: {}", self.target_resizes));
                    let t = self.active_target();
                    ui.label(format!("targets: {}×{} @ 1× and 4× (preallocated)", t.width, t.height));
                });
        }
        if self.show_right {
            egui::Panel::right("right_panel")
                .resizable(true)
                .default_size(220.0)
                .show(ui, |ui| {
                    ui.heading("Inspector");
                    ui.label("M0 canvas spike");
                    ui.label("M1/M2 replace this placeholder with layers, scalars, colorbar.");
                });
        }
        egui::Panel::bottom("status_bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("ppp: {ppp:.2}"));
                ui.separator();
                ui.label(format!("offscreen renders: {}", self.offscreen_renders));
            });
        });

        let mut want_size: Option<(u32, u32)> = None;
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                let avail = ui.available_size();
                let w = ((avail.x * ppp).round() as u32).max(1);
                let h = ((avail.y * ppp).round() as u32).max(1);
                if !self.target1.matches(w, h, 1) {
                    want_size = Some((w, h));
                }
                if wants_to_render(self.bench_frames, self.bench_done) {
                    self.needs_render = true;
                }
                ui.add(
                    egui::Image::new(egui::load::SizedTexture::new(self.texture_id, avail))
                        .fit_to_exact_size(avail),
                );
            });

        let renderer = self.renderer.clone();
        if let Some((w, h)) = want_size {
            // Real canvas resize: recreate both preallocated targets together.
            self.target1 = OffscreenTarget::new(&self.device, w, h, 1);
            self.target4 = OffscreenTarget::new(&self.device, w, h, 4);
            let view = if self.use_msaa4 {
                self.target4.final_view()
            } else {
                self.target1.final_view()
            };
            renderer.write().update_egui_texture_from_wgpu_texture(
                &self.device,
                view,
                wgpu::FilterMode::Linear,
                self.texture_id,
            );
            self.applied_msaa4 = self.use_msaa4;
            self.target_resizes += 1;
            self.needs_render = true;
        } else if self.use_msaa4 != self.applied_msaa4 {
            // MSAA toggle: no target reallocation; just point egui at the other preallocated view.
            let view = if self.use_msaa4 {
                self.target4.final_view()
            } else {
                self.target1.final_view()
            };
            renderer.write().update_egui_texture_from_wgpu_texture(
                &self.device,
                view,
                wgpu::FilterMode::Linear,
                self.texture_id,
            );
            self.applied_msaa4 = self.use_msaa4;
            self.needs_render = true;
        }
        if self.needs_render {
            self.render_canvas();
            self.needs_render = false;
        }

        // ---- optional bench driver (total eframe frame interval with continuous repaint) ----
        if let Some(target_frames) = self.bench_frames
            && !self.bench_done
        {
            let now = Instant::now();
            if let Some(last) = self.bench_last {
                self.bench_times
                    .push(now.duration_since(last).as_secs_f64() * 1000.0);
            }
            self.bench_last = Some(now);
            if self.bench_times.len() as u32 >= target_frames {
                let mut t = self.bench_times.clone();
                t.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                let avg = t.iter().sum::<f64>() / t.len().max(1) as f64;
                let p50 = t[t.len() / 2];
                let p95 = t[((t.len() - 1) as f64 * 0.95).round() as usize];
                eprintln!(
                    "bench: frames={} avg_frame_ms={:.2} p50={:.2} p95={:.2} fps={:.1} offscreen_renders={} target_resizes={} (triangle spike only, not the 1M-cell perf spike)",
                    t.len(),
                    avg,
                    p50,
                    p95,
                    if avg > 0.0 { 1000.0 / avg } else { 0.0 },
                    self.offscreen_renders,
                    self.target_resizes
                );
                self.bench_done = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                ctx.request_repaint();
            }
        }

        // ---- optional idle smoke driver (UI timer repaints must not re-render the offscreen canvas) ----
        if let (Some(start), Some(secs)) = (self.smoke_start, self.smoke_secs) {
            let elapsed = start.elapsed().as_secs_f32();
            if elapsed >= secs {
                eprintln!(
                    "smoke: elapsed={:.2}s offscreen_renders={} target_resizes={} (idle offscreen renders must stay 1 after first frame)",
                    elapsed, self.offscreen_renders, self.target_resizes
                );
                self.smoke_start = None;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
    }
}

fn wants_to_render(bench_frames: Option<u32>, bench_done: bool) -> bool {
    bench_frames.is_some() && !bench_done
}

fn main() {
    let _guard = logging::init_logging("d3dview");
    logging::install_panic_hook("d3dview");
    let mut wgpu_options = egui_wgpu::WgpuConfiguration {
        surface: egui_wgpu::SurfaceConfig {
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: Some(1),
        },
        ..Default::default()
    };
    // Honour D3D_ADAPTER (name substring or index) in the GUI too, not just the CLI.
    if let Ok(hint) = std::env::var("D3D_ADAPTER")
        && let egui_wgpu::WgpuSetup::CreateNew(mut create_new) = wgpu_options.wgpu_setup
    {
        create_new.native_adapter_selector = Some(Arc::new(move |adapters, surface| {
            d3d_render::adapter::pick_adapter_from(adapters, Some(&hint), false, surface)
        }));
        wgpu_options.wgpu_setup = egui_wgpu::WgpuSetup::CreateNew(create_new);
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_title("d3dview — M0 canvas spike"),
        renderer: eframe::Renderer::Wgpu,
        wgpu_options,
        ..Default::default()
    };
    let result = eframe::run_native(
        "d3dview",
        options,
        Box::new(|cc| D3dApp::new(cc).map(|app| Box::new(app) as Box<dyn eframe::App>)),
    );
    if let Err(e) = result {
        eprintln!("d3dview failed: {e}");
        std::process::exit(1);
    }
}
