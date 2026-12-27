//! M0 headless overlay-text spike: renders labels with the renderer-owned fontdue/wgpu
//! text layer to a PNG without any window/surface/egui dependency.
//!
//! `cargo run -p d3d-render --example headless_text -- out.png [--msaa 1|4] [--backend auto] [--adapter NAME]`

use std::path::PathBuf;

use d3d_render::target::{OffscreenTarget, TARGET_FORMAT, render_to_png};
use d3d_render::text::load_inter_font;
use d3d_render::{AdapterOptions, GpuContext, TextRenderer};

fn main() {
    let mut args = std::env::args().skip(1);
    let mut out = PathBuf::from("spike_text.png");
    let mut msaa: u32 = 1;
    let mut backend: Option<String> = None;
    let mut adapter: Option<String> = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--msaa" => msaa = args.next().and_then(|v| v.parse().ok()).unwrap_or(1),
            "--backend" => backend = args.next(),
            "--adapter" => adapter = args.next(),
            other => out = PathBuf::from(other),
        }
    }
    let ctx = match GpuContext::new(&AdapterOptions {
        backend,
        adapter,
        prefer_cpu: false,
    }) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(6);
        }
    };
    let (w, h) = (1024u32, 512u32);
    let target = OffscreenTarget::new(&ctx.device, w, h, msaa);
    let text = TextRenderer::new(&ctx.device, TARGET_FORMAT, msaa, load_inter_font());
    let clear = wgpu::Color {
        r: 0.05,
        g: 0.06,
        b: 0.08,
        a: 1.0,
    };
    render_to_png(
        &ctx.device,
        &ctx.queue,
        &target,
        clear,
        |pass| {
            text.draw_text(
                &ctx.device,
                &ctx.queue,
                pass,
                "Bathymetry z (m)",
                48.0,
                40.0,
                34.0,
                [235, 238, 242],
                w,
                h,
            );
            text.draw_text(
                &ctx.device,
                &ctx.queue,
                pass,
                "0",
                64.0,
                140.0,
                22.0,
                [200, 205, 212],
                w,
                h,
            );
            text.draw_text(
                &ctx.device,
                &ctx.queue,
                pass,
                "-10",
                64.0,
                200.0,
                22.0,
                [200, 205, 212],
                w,
                h,
            );
            text.draw_text(
                &ctx.device,
                &ctx.queue,
                pass,
                "-20",
                64.0,
                260.0,
                22.0,
                [200, 205, 212],
                w,
                h,
            );
            text.draw_text(
                &ctx.device,
                &ctx.queue,
                pass,
                "Renderer-owned overlay text (no egui)",
                64.0,
                360.0,
                24.0,
                [150, 200, 230],
                w,
                h,
            );
            text.draw_text(
                &ctx.device,
                &ctx.queue,
                pass,
                "2026-12-28 12:00 UTC",
                64.0,
                410.0,
                20.0,
                [130, 210, 170],
                w,
                h,
            );
        },
        &out,
    )
    .expect("render headless text png");
    println!(
        "wrote {} (adapter: {} [{}], msaa={}x, {}x{})",
        out.display(),
        ctx.report.name,
        ctx.report.backend,
        msaa,
        w,
        h
    );
}
