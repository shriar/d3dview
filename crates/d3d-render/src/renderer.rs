//! Window-free, egui-free sparse-tile wgpu renderer with node/face/edge scalar coloring,
//! 256×1 RGBA LUT colormaps, Linear/Symlog/Power stretch, LUT-colored premultiplied preview
//! raster, renderer-owned colorbar/overlays, and deterministic export API.
//!
//! Precision rule: CPU computes `rel_origin = (tile_origin - camera_center)` in `f64` and
//! uploads that small delta as `f32` per tile uniform. Large Web Mercator coordinates are
//! never subtracted in WGSL.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytemuck::{Pod, Zeroable};
use d3d_core::geo::ScalarLocation;
use d3d_core::{OverlayConfig, Stretch};
use fontdue::Font;
use wgpu::util::DeviceExt;

use crate::RenderError;
use crate::camera::{Camera2D, inverse_web_mercator};
use crate::colormap::{
    Colormap, LUT_SIZE, build_lut_rgba, colorbar_ticks, format_tick, normalize_scalar, sample_lut,
    smart_default_range, symlog_linthresh,
};
use crate::quality::QualityDecision;
use crate::target::{OffscreenTarget, TARGET_FORMAT, readback_rgba};
use crate::text::{TextRenderer, load_inter_font};
use crate::tiles::{MeshCpuTiles, TileAabb, TileBvh, build_premultiplied_mips};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CameraUniform {
    /// `(viewport_w, viewport_h, pixels_per_meter, _pad)`
    viewport_scale: [f32; 4],
    color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TileUniform {
    /// `(tile_origin - camera_center)` computed in f64 on CPU, cast to f32.
    rel_origin: [f32; 2],
    half_size: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ScalarUniform {
    /// `(range_min, range_max, linthresh, opacity)`
    range: [f32; 4],
    /// `(stretch_mode: 0=lin,1=symlog,2=power; clip: 0/1; nan_opaque: 0/1; _pad)`
    flags: [u32; 4],
    /// `(nan_r, nan_g, nan_b, 1.0)`
    nan_color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ScreenVert {
    pos: [f32; 2],
    color: [f32; 4],
}

const TILE_WGSL: &str = r#"
struct Camera {
    viewport_scale: vec4<f32>,
    color: vec4<f32>,
};

struct Tile {
    rel_origin: vec2<f32>,
    half_size: vec2<f32>,
};

@group(0) @binding(0) var<uniform> cam: Camera;
@group(1) @binding(0) var<uniform> tile: Tile;

@vertex
fn vs_main(@location(0) local_pos: vec2<f32>) -> @builtin(position) vec4<f32> {
    let world_rel = local_pos + tile.rel_origin;
    let ppm = cam.viewport_scale.z;
    return vec4<f32>(
        (world_rel.x * ppm) / (cam.viewport_scale.x * 0.5),
        (world_rel.y * ppm) / (cam.viewport_scale.y * 0.5),
        0.0,
        1.0
    );
}

@fragment
fn fs_main() -> @location(0) vec4<f32> {
    return cam.color;
}
"#;

const SCALAR_WGSL: &str = r#"
struct Camera {
    viewport_scale: vec4<f32>,
    color: vec4<f32>,
};

struct Tile {
    rel_origin: vec2<f32>,
    half_size: vec2<f32>,
};

struct ScalarParams {
    range: vec4<f32>,
    flags: vec4<u32>,
    nan_color: vec4<f32>,
};

@group(0) @binding(0) var<uniform> cam: Camera;
@group(1) @binding(0) var<uniform> tile: Tile;
@group(2) @binding(0) var<uniform> sp: ScalarParams;
@group(2) @binding(1) var lut_sampler: sampler;
@group(2) @binding(2) var lut_tex: texture_2d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) val: f32,
    // Explicit NaN flag (0/1) interpolated as a normal float: some GPUs do not preserve NaN
    // through varying interpolation, which would otherwise turn NaN cells into value 0.
    @location(1) nan_flag: f32,
};

@vertex
fn vs_main(@location(0) local_pos: vec2<f32>, @location(1) scalar: f32) -> VsOut {
    let world_rel = local_pos + tile.rel_origin;
    let ppm = cam.viewport_scale.z;
    // Ordered range check: false for NaN/Inf regardless of NaN comparison semantics.
    let finite = (scalar >= -3.4e37) && (scalar <= 3.4e37);
    var out: VsOut;
    out.pos = vec4<f32>(
        (world_rel.x * ppm) / (cam.viewport_scale.x * 0.5),
        (world_rel.y * ppm) / (cam.viewport_scale.y * 0.5),
        0.0,
        1.0
    );
    out.val = select(0.0, scalar, finite);
    out.nan_flag = select(1.0, 0.0, finite);
    return out;
}

fn symlog(v: f32, lt: f32) -> f32 {
    return sign(v) * log(1.0 + abs(v) / max(lt, 1e-6));
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let v = in.val;
    // Detect NaN / Inf via the interpolated flag plus an ordered range check.
    if (in.nan_flag > 0.0 || !(v >= -3.4e37 && v <= 3.4e37)) {
        if (sp.flags.z != 0u) {
            return vec4<f32>(sp.nan_color.rgb, sp.range.w);
        }
        discard;
    }
    let lo = min(sp.range.x, sp.range.y);
    let hi = max(sp.range.x, sp.range.y);
    let span = max(hi - lo, 1e-6);
    var u = 0.5;
    if (sp.flags.x == 0u) {
        u = (v - lo) / span;
    } else if (sp.flags.x == 1u) {
        let lt = max(sp.range.z, 1e-6);
        let a = symlog(lo, lt);
        let b = symlog(hi, lt);
        u = (symlog(v, lt) - a) / max(b - a, 1e-6);
    } else {
        let lin = clamp((v - lo) / span, 0.0, 1.0);
        u = sqrt(lin);
    }
    if (sp.flags.y != 0u) {
        u = clamp(u, 0.0, 1.0);
    } else if (u < 0.0 || u > 1.0) {
        discard;
    }
    let c = textureSample(lut_tex, lut_sampler, vec2<f32>(u, 0.5));
    return vec4<f32>(c.rgb, c.a * sp.range.w);
}
"#;

const PREVIEW_WGSL: &str = r#"
struct Camera {
    viewport_scale: vec4<f32>,
    color: vec4<f32>,
};

struct Tile {
    rel_origin: vec2<f32>,
    half_size: vec2<f32>,
};

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@group(0) @binding(0) var<uniform> cam: Camera;
@group(1) @binding(0) var<uniform> tile: Tile;
@group(2) @binding(0) var preview_sampler: sampler;
@group(2) @binding(1) var preview_tex: texture_2d<f32>;

@vertex
fn vs_main(@location(0) corner: vec2<f32>) -> VsOut {
    let world_rel = tile.rel_origin + corner * tile.half_size;
    let ppm = cam.viewport_scale.z;
    var out: VsOut;
    out.pos = vec4<f32>(
        (world_rel.x * ppm) / (cam.viewport_scale.x * 0.5),
        (world_rel.y * ppm) / (cam.viewport_scale.y * 0.5),
        0.0,
        1.0
    );
    out.uv = vec2<f32>(corner.x * 0.5 + 0.5, 0.5 - corner.y * 0.5);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let s = textureSample(preview_tex, preview_sampler, in.uv);
    return vec4<f32>(s.rgb * cam.color.a, s.a * cam.color.a);
}
"#;

const OVERLAY_WGSL: &str = r#"
struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_main(@location(0) pos: vec2<f32>, @location(1) color: vec4<f32>) -> VsOut {
    var out: VsOut;
    out.pos = vec4<f32>(pos, 0.0, 1.0);
    out.color = color;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    return in.color;
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PointVertex {
    pos: [f32; 2],
    scalar: f32,
}

const POINT_WGSL: &str = r#"
struct Camera {
    viewport_scale: vec4<f32>,
    color: vec4<f32>,
};

struct Tile {
    rel_origin: vec2<f32>,
    // x = point diameter in pixels; y unused
    half_size: vec2<f32>,
};

struct ScalarParams {
    range: vec4<f32>,
    flags: vec4<u32>,
    nan_color: vec4<f32>,
};

@group(0) @binding(0) var<uniform> cam: Camera;
@group(1) @binding(0) var<uniform> tile: Tile;
@group(2) @binding(0) var<uniform> sp: ScalarParams;
@group(2) @binding(1) var lut_sampler: sampler;
@group(2) @binding(2) var lut_tex: texture_2d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) val: f32,
    @location(2) nan_flag: f32,
};

@vertex
fn vs_main(
    @builtin(vertex_index) vid: u32,
    @location(0) local_pos: vec2<f32>,
    @location(1) scalar: f32,
) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(1.0, -1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, 1.0),
    );
    let corner = corners[vid];
    let world_rel = local_pos + tile.rel_origin;
    let ppm = cam.viewport_scale.z;
    let vp = cam.viewport_scale.xy;
    let size_px = max(tile.half_size.x, 1.0);
    let finite = (scalar >= -3.4e37) && (scalar <= 3.4e37);
    var out: VsOut;
    out.pos = vec4<f32>(
        (world_rel.x * ppm + corner.x * size_px * 0.5) / (vp.x * 0.5),
        (world_rel.y * ppm + corner.y * size_px * 0.5) / (vp.y * 0.5),
        0.0,
        1.0
    );
    out.uv = corner;
    out.val = select(0.0, scalar, finite);
    out.nan_flag = select(1.0, 0.0, finite);
    return out;
}

fn symlog(v: f32, lt: f32) -> f32 {
    return sign(v) * log(1.0 + abs(v) / max(lt, 1e-6));
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    if (dot(in.uv, in.uv) > 1.0) {
        discard;
    }
    let v = in.val;
    if (in.nan_flag > 0.0 || !(v >= -3.4e37 && v <= 3.4e37)) {
        if (sp.flags.z != 0u) {
            return vec4<f32>(sp.nan_color.rgb, sp.range.w);
        }
        discard;
    }
    let lo = min(sp.range.x, sp.range.y);
    let hi = max(sp.range.x, sp.range.y);
    let span = max(hi - lo, 1e-6);
    var u = 0.5;
    if (sp.flags.x == 0u) {
        u = (v - lo) / span;
    } else if (sp.flags.x == 1u) {
        let lt = max(sp.range.z, 1e-6);
        let a = symlog(lo, lt);
        let b = symlog(hi, lt);
        u = (symlog(v, lt) - a) / max(b - a, 1e-6);
    } else {
        let lin = clamp((v - lo) / span, 0.0, 1.0);
        u = sqrt(lin);
    }
    if (sp.flags.y != 0u) {
        u = clamp(u, 0.0, 1.0);
    } else if (u < 0.0 || u > 1.0) {
        discard;
    }
    let c = textureSample(lut_tex, lut_sampler, vec2<f32>(u, 0.5));
    return vec4<f32>(c.rgb, c.a * sp.range.w);
}
"#;

/// Style parameters for scalar coloring (uniform/LUT updates — zero geometry re-uploads).
#[derive(Debug, Clone)]
pub struct ScalarStyle {
    pub active: bool,
    pub domain: ScalarLocation,
    pub name: String,
    pub units: String,
    pub colormap: Colormap,
    pub reverse: bool,
    pub stretch: Stretch,
    pub range_min: f64,
    pub range_max: f64,
    pub clip: bool,
    pub show_nan_swatch: bool,
    pub nan_color: [f32; 3],
    pub opacity: f32,
}

impl Default for ScalarStyle {
    fn default() -> Self {
        Self {
            active: false,
            domain: ScalarLocation::Node,
            name: "z".into(),
            units: "m".into(),
            colormap: Colormap::Bathymetry,
            reverse: false,
            stretch: Stretch::Linear,
            range_min: -10.0,
            range_max: 2.0,
            clip: true,
            show_nan_swatch: true,
            nan_color: [0.33, 0.37, 0.41],
            opacity: 1.0,
        }
    }
}

/// High-level scalar render request used by `d3d-cli render` and `d3dview`.
#[derive(Debug, Clone)]
pub struct ScalarRenderOptions {
    pub domain: ScalarLocation,
    pub name: String,
    pub units: String,
    pub values: Vec<f32>,
    pub colormap: Colormap,
    pub reverse: bool,
    pub stretch: Stretch,
    pub range_min: Option<f64>,
    pub range_max: Option<f64>,
    pub auto_percentile: Option<(f64, f64)>,
    pub clip: bool,
    pub show_nan_swatch: bool,
    pub nan_color: [f32; 3],
    pub opacity: f32,
    pub draw_edges: bool,
    pub force_edges: bool,
}

impl ScalarRenderOptions {
    pub fn resolve_style(&self) -> ScalarStyle {
        let (min, max) = match (self.range_min, self.range_max) {
            (Some(lo), Some(hi)) => (lo, hi),
            _ => {
                if let Some((p_lo, p_hi)) = self.auto_percentile {
                    crate::colormap::percentile_range(&self.values, p_lo, p_hi)
                        .unwrap_or((-1.0, 1.0))
                } else {
                    smart_default_range(&self.values, self.colormap)
                }
            }
        };
        ScalarStyle {
            active: true,
            domain: self.domain,
            name: self.name.clone(),
            units: self.units.clone(),
            colormap: self.colormap,
            reverse: self.reverse,
            stretch: self.stretch,
            range_min: self.range_min.unwrap_or(min),
            range_max: self.range_max.unwrap_or(max),
            clip: self.clip,
            show_nan_swatch: self.show_nan_swatch,
            nan_color: self.nan_color,
            opacity: self.opacity,
        }
    }
}

struct TileGpu {
    origin: [f64; 2],
    #[allow(dead_code)]
    bounds: TileAabb,
    // Geometry (uploaded once at load; never touched by style or scalar slice updates).
    vb: wgpu::Buffer,
    tri_ib: Option<(wgpu::Buffer, u32)>,
    edge_ib: Option<(wgpu::Buffer, u32)>,
    vertex_count: u32,
    face_corner_vb: Option<(wgpu::Buffer, u32)>,
    edge_pos_vb: Option<(wgpu::Buffer, u32)>,
    // Decoupled scalar buffers (`write_scalar_slice` updates ONLY these).
    node_scalar_vb: wgpu::Buffer,
    face_scalar_vb: Option<wgpu::Buffer>,
    edge_scalar_vb: Option<wgpu::Buffer>,
    /// Per-face-corner global face id buffer (`u32`) for `RG32Uint` GPU picking.
    face_id_vb: Option<wgpu::Buffer>,
    // Global index mappings for fast slice writes.
    local_to_node: Vec<u32>,
    tri_face_ids: Vec<u32>,
    edge_ids: Vec<u32>,
    uniform_buf: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    edge_len_p90_m: f64,
    node_spacing_median_m: f64,
}

/// GPU resource shared across layers referencing the same mesh.
pub struct MeshGpuResource {
    pub bounds: TileAabb,
    pub bvh: TileBvh,
    pub node_count: usize,
    pub face_count: usize,
    pub edge_count: usize,
    pub global_median_edge_m: f64,
    pub is_geographic: bool,
    pub total_tiles: usize,
    tiles: Vec<Option<TileGpu>>,
    pending_cpu: Option<MeshCpuTiles>,
    next_upload_idx: usize,
    preview_w: u32,
    preview_h: u32,
    preview_mean_scalar: Vec<f32>,
    preview_coverage: Vec<u32>,
    preview_bg: wgpu::BindGroup,
    preview_ub: wgpu::Buffer,
    preview_tile_bg: wgpu::BindGroup,
    preview_tex: wgpu::Texture,
    pub gpu_bytes: usize,
    pub geometry_uploads_since_style: u64,
    pub scalar_slice_uploads: u64,
    last_node_scalar: Option<Vec<f32>>,
    last_face_scalar: Option<Vec<f32>>,
    last_edge_scalar: Option<Vec<f32>>,
    /// World-space face-centroid samples (guaranteed inside mesh cells) for scripted pick benches.
    pick_samples: Vec<[f64; 2]>,
}

/// Samples world-space triangle centroids spread across non-empty tiles. Centroids are
/// guaranteed to lie inside cells, so scripted picking on sparse meshes always hits.
fn sample_face_centroids(cpu: &MeshCpuTiles, max_count: usize) -> Vec<[f64; 2]> {
    let mut out = Vec::new();
    if max_count == 0 || cpu.tiles.is_empty() {
        return out;
    }
    let per_tile = (max_count / cpu.tiles.len()).max(1);
    for tile in &cpu.tiles {
        if tile.tri_indices.len() < 3 {
            continue;
        }
        let mut taken = 0usize;
        for tri in tile.tri_indices.as_chunks::<3>().0 {
            let (a, b, c) = (
                tile.positions[tri[0] as usize],
                tile.positions[tri[1] as usize],
                tile.positions[tri[2] as usize],
            );
            out.push([
                tile.origin[0] + (a[0] as f64 + b[0] as f64 + c[0] as f64) / 3.0,
                tile.origin[1] + (a[1] as f64 + b[1] as f64 + c[1] as f64) / 3.0,
            ]);
            taken += 1;
            if taken >= per_tile || out.len() >= max_count {
                break;
            }
        }
        if out.len() >= max_count {
            break;
        }
    }
    out
}

impl MeshGpuResource {
    pub fn uploaded_tiles(&self) -> usize {
        self.next_upload_idx
    }

    pub fn is_fully_uploaded(&self) -> bool {
        self.pending_cpu.is_none()
    }

    pub fn upload_fraction(&self) -> f32 {
        if self.total_tiles == 0 {
            1.0
        } else {
            self.next_upload_idx as f32 / self.total_tiles as f32
        }
    }

    /// Seeds initial node scalar values before tiles upload so each tile's `node_scalar_vb`
    /// is populated during `upload_next_within_budget` with zero main-thread `write_buffer` spike.
    pub fn seed_initial_node_scalar(&mut self, values: Vec<f32>) {
        self.last_node_scalar = Some(values);
    }

    /// Returns world-space tile origins (for scripted pick benchmarks over sparse meshes).
    pub fn tile_origins(&self, max_count: usize) -> Vec<[f64; 2]> {
        if self.pick_samples.is_empty()
            && let Some(cpu) = &self.pending_cpu
        {
            return sample_face_centroids(cpu, max_count);
        }
        self.pick_samples.iter().take(max_count).copied().collect()
    }

    /// Uploads queued tiles onto the GPU within `budget` (2–4 ms/frame).
    pub fn upload_next_within_budget(
        &mut self,
        renderer: &SceneRenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        budget: Duration,
    ) -> usize {
        let Some(cpu) = self.pending_cpu.as_ref() else {
            return 0;
        };
        let start = Instant::now();
        let mut uploaded = 0usize;
        while self.next_upload_idx < cpu.tiles.len() {
            let idx = self.next_upload_idx;
            let td = &cpu.tiles[idx];
            let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("d3d-tile-vb"),
                contents: bytemuck::cast_slice(&td.positions),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let mut bytes = std::mem::size_of_val(td.positions.as_slice());

            let tri_ib = if td.tri_indices.is_empty() {
                None
            } else {
                bytes += std::mem::size_of_val(td.tri_indices.as_slice());
                Some((
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("d3d-tile-tri-ib"),
                        contents: bytemuck::cast_slice(&td.tri_indices),
                        usage: wgpu::BufferUsages::INDEX,
                    }),
                    td.tri_indices.len() as u32,
                ))
            };
            let edge_ib = if td.edge_indices.is_empty() {
                None
            } else {
                bytes += std::mem::size_of_val(td.edge_indices.as_slice());
                Some((
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("d3d-tile-edge-ib"),
                        contents: bytemuck::cast_slice(&td.edge_indices),
                        usage: wgpu::BufferUsages::INDEX,
                    }),
                    td.edge_indices.len() as u32,
                ))
            };

            let face_corner_vb = if td.face_corner_positions.is_empty() {
                None
            } else {
                bytes += std::mem::size_of_val(td.face_corner_positions.as_slice());
                Some((
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("d3d-tile-face-vb"),
                        contents: bytemuck::cast_slice(&td.face_corner_positions),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
                    td.face_corner_positions.len() as u32,
                ))
            };
            let edge_pos_vb = if td.edge_vertex_positions.is_empty() {
                None
            } else {
                bytes += std::mem::size_of_val(td.edge_vertex_positions.as_slice());
                Some((
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("d3d-tile-edge-pos-vb"),
                        contents: bytemuck::cast_slice(&td.edge_vertex_positions),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
                    td.edge_vertex_positions.len() as u32,
                ))
            };

            // Decoupled scalar buffers initialized to NaN (or populated if a slice arrived early).
            let mut node_vals = vec![f32::NAN; td.local_to_node.len().max(1)];
            if let Some(src) = &self.last_node_scalar {
                for (li, &gi) in td.local_to_node.iter().enumerate() {
                    if let Some(&v) = src.get(gi as usize) {
                        node_vals[li] = v;
                    }
                }
            }
            bytes += std::mem::size_of_val(node_vals.as_slice());
            let node_scalar_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("d3d-tile-node-scalar"),
                contents: bytemuck::cast_slice(&node_vals),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            });

            let face_scalar_vb = if td.tri_face_ids.is_empty() {
                None
            } else {
                let mut fvals = vec![f32::NAN; td.tri_face_ids.len() * 3];
                if let Some(src) = &self.last_face_scalar {
                    for (ti, &fi) in td.tri_face_ids.iter().enumerate() {
                        let v = src.get(fi as usize).copied().unwrap_or(f32::NAN);
                        fvals[ti * 3] = v;
                        fvals[ti * 3 + 1] = v;
                        fvals[ti * 3 + 2] = v;
                    }
                }
                bytes += std::mem::size_of_val(fvals.as_slice());
                Some(
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("d3d-tile-face-scalar"),
                        contents: bytemuck::cast_slice(&fvals),
                        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    }),
                )
            };

            let face_id_vb = if td.tri_face_ids.is_empty() {
                None
            } else {
                let mut fids = Vec::with_capacity(td.tri_face_ids.len() * 3);
                for &fi in &td.tri_face_ids {
                    fids.push(fi);
                    fids.push(fi);
                    fids.push(fi);
                }
                bytes += std::mem::size_of_val(fids.as_slice());
                Some(
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("d3d-tile-face-ids"),
                        contents: bytemuck::cast_slice(&fids),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
                )
            };

            let edge_scalar_vb = if td.edge_ids.is_empty() {
                None
            } else {
                let mut evals = vec![f32::NAN; td.edge_ids.len() * 2];
                if let Some(src) = &self.last_edge_scalar {
                    for (li, &ei) in td.edge_ids.iter().enumerate() {
                        let v = src.get(ei as usize).copied().unwrap_or(f32::NAN);
                        evals[li * 2] = v;
                        evals[li * 2 + 1] = v;
                    }
                }
                bytes += std::mem::size_of_val(evals.as_slice());
                Some(
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("d3d-tile-edge-scalar"),
                        contents: bytemuck::cast_slice(&evals),
                        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    }),
                )
            };

            let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("d3d-tile-ub"),
                contents: bytemuck::bytes_of(&TileUniform {
                    rel_origin: [0.0, 0.0],
                    half_size: [1.0, 1.0],
                }),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("d3d-tile-bg"),
                layout: &renderer.tile_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buf.as_entire_binding(),
                }],
            });
            self.gpu_bytes += bytes;
            self.geometry_uploads_since_style += 1;
            self.tiles[idx] = Some(TileGpu {
                origin: td.origin,
                bounds: td.bounds,
                vb,
                tri_ib,
                edge_ib,
                vertex_count: td.positions.len() as u32,
                face_corner_vb,
                edge_pos_vb,
                node_scalar_vb,
                face_scalar_vb,
                edge_scalar_vb,
                face_id_vb,
                local_to_node: td.local_to_node.clone(),
                tri_face_ids: td.tri_face_ids.clone(),
                edge_ids: td.edge_ids.clone(),
                uniform_buf,
                bind_group,
                edge_len_p90_m: td.edge_len_p90_m,
                node_spacing_median_m: td.node_spacing_median_m,
            });
            self.next_upload_idx += 1;
            uploaded += 1;
            if start.elapsed() >= budget {
                break;
            }
        }
        let _ = queue;
        if self.next_upload_idx >= cpu.tiles.len() {
            self.pending_cpu = None;
        }
        uploaded
    }

    pub fn upload_all(
        &mut self,
        renderer: &SceneRenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) {
        self.upload_next_within_budget(renderer, device, queue, Duration::from_secs(60));
    }

    /// Updates decoupled scalar buffers for `domain` with **zero geometry re-uploads**.
    /// Supports per-slice `NaN` values (e.g. wetting/drying in Phase 2 `*_map.nc`).
    pub fn write_scalar_slice(
        &mut self,
        queue: &wgpu::Queue,
        domain: ScalarLocation,
        values: &[f32],
    ) {
        match domain {
            ScalarLocation::Node => {
                let mut scratch = Vec::new();
                for tile in self.tiles.iter().flatten() {
                    scratch.clear();
                    scratch.reserve(tile.local_to_node.len());
                    for &gi in &tile.local_to_node {
                        scratch.push(values.get(gi as usize).copied().unwrap_or(f32::NAN));
                    }
                    if !scratch.is_empty() {
                        queue.write_buffer(&tile.node_scalar_vb, 0, bytemuck::cast_slice(&scratch));
                    }
                }
                self.last_node_scalar = Some(values.to_vec());
            }
            ScalarLocation::Face => {
                let mut scratch = Vec::new();
                for tile in self.tiles.iter().flatten() {
                    let Some(buf) = &tile.face_scalar_vb else {
                        continue;
                    };
                    scratch.clear();
                    scratch.reserve(tile.tri_face_ids.len() * 3);
                    for &fi in &tile.tri_face_ids {
                        let v = values.get(fi as usize).copied().unwrap_or(f32::NAN);
                        scratch.push(v);
                        scratch.push(v);
                        scratch.push(v);
                    }
                    if !scratch.is_empty() {
                        queue.write_buffer(buf, 0, bytemuck::cast_slice(&scratch));
                    }
                }
                self.last_face_scalar = Some(values.to_vec());
            }
            ScalarLocation::Edge => {
                let mut scratch = Vec::new();
                for tile in self.tiles.iter().flatten() {
                    let Some(buf) = &tile.edge_scalar_vb else {
                        continue;
                    };
                    scratch.clear();
                    scratch.reserve(tile.edge_ids.len() * 2);
                    for &ei in &tile.edge_ids {
                        let v = values.get(ei as usize).copied().unwrap_or(f32::NAN);
                        scratch.push(v);
                        scratch.push(v);
                    }
                    if !scratch.is_empty() {
                        queue.write_buffer(buf, 0, bytemuck::cast_slice(&scratch));
                    }
                }
                self.last_edge_scalar = Some(values.to_vec());
            }
        }
        self.scalar_slice_uploads += 1;
    }

    /// Recolors the premultiplied-alpha mipmapped overview preview texture using the active
    /// colormap LUT & stretch (zero geometry uploads, empty pixels stay `(0,0,0,0)`).
    pub fn recolor_preview(&mut self, queue: &wgpu::Queue, style: &ScalarStyle) {
        let level0 = colorize_preview_level0(
            self.preview_w,
            self.preview_h,
            &self.preview_coverage,
            &self.preview_mean_scalar,
            style,
        );
        let mips = build_premultiplied_mips(self.preview_w, self.preview_h, level0);
        for (level, (mw, mh, data)) in mips.iter().enumerate() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.preview_tex,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(mw * 4),
                    rows_per_image: Some(*mh),
                },
                wgpu::Extent3d {
                    width: *mw,
                    height: *mh,
                    depth_or_array_layers: 1,
                },
            );
        }
        self.geometry_uploads_since_style = 0;
    }

    pub fn reset_geom_upload_counter(&mut self) {
        self.geometry_uploads_since_style = 0;
    }

    pub(crate) fn pick_tile_buffers(
        &self,
        _device: &wgpu::Device,
        tile_idx: usize,
    ) -> Option<(wgpu::Buffer, wgpu::Buffer, u32, [f64; 2])> {
        let tile = self.tiles.get(tile_idx)?.as_ref()?;
        let (fpos, vcount) = tile.face_corner_vb.as_ref()?;
        let fid = tile.face_id_vb.as_ref()?;
        Some((fpos.clone(), fid.clone(), *vcount, tile.origin))
    }
}

/// Pre-colors a CPU `PreviewRaster` mip chain using `style` so background loader threads
/// finish preview LUT coloring off the UI thread (zero main-thread hitch on load).
pub fn colorize_preview_cpu(preview: &mut crate::tiles::PreviewRaster, style: &ScalarStyle) {
    let level0 = colorize_preview_level0(
        preview.width,
        preview.height,
        &preview.coverage,
        &preview.mean_scalar,
        style,
    );
    preview.mips = build_premultiplied_mips(preview.width, preview.height, level0);
}

fn colorize_preview_level0(
    width: u32,
    height: u32,
    coverage: &[u32],
    mean_scalar: &[f32],
    style: &ScalarStyle,
) -> Vec<u8> {
    let n_px = (width * height) as usize;
    let mut level0 = vec![0u8; n_px * 4];
    let nan_rgb = [
        (style.nan_color[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (style.nan_color[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (style.nan_color[2].clamp(0.0, 1.0) * 255.0).round() as u8,
    ];
    for i in 0..n_px {
        if coverage[i] == 0 {
            continue;
        }
        let val = mean_scalar[i];
        if !style.active {
            level0[i * 4] = 32;
            level0[i * 4 + 1] = 114;
            level0[i * 4 + 2] = 168;
            level0[i * 4 + 3] = 255;
        } else if !val.is_finite() {
            if style.show_nan_swatch {
                level0[i * 4] = nan_rgb[0];
                level0[i * 4 + 1] = nan_rgb[1];
                level0[i * 4 + 2] = nan_rgb[2];
                level0[i * 4 + 3] = 255;
            }
        } else {
            let u = normalize_scalar(
                val as f64,
                style.range_min,
                style.range_max,
                style.stretch,
                style.clip,
            );
            if !(0.0..=1.0).contains(&u) {
                continue;
            }
            let c = sample_lut(style.colormap, u as f32, style.reverse);
            level0[i * 4] = c[0];
            level0[i * 4 + 1] = c[1];
            level0[i * 4 + 2] = c[2];
            level0[i * 4 + 3] = 255;
        }
    }
    level0
}

/// Statistics returned by a single rendered frame (drives the `F3` Perf HUD).
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameStats {
    pub visible_tiles: usize,
    pub total_tiles: usize,
    pub uploaded_tiles: usize,
    pub triangles_submitted: u64,
    pub lines_submitted: u64,
    pub points_submitted: u64,
    pub used_preview: bool,
    pub drew_edges: bool,
    pub edges_lod_hidden: bool,
    pub drew_nodes: bool,
    pub sample_count: u32,
    pub gpu_bytes: usize,
    pub geom_uploads_since_style: u64,
}

#[derive(Debug, Clone)]
pub struct LayerDrawOptions {
    pub draw_fill: bool,
    pub fill_color: [f32; 4],
    pub draw_edges: bool,
    pub edge_color: [f32; 4],
    pub draw_nodes: bool,
    pub node_color: [f32; 4],
    pub force_edges: bool,
    pub force_nodes: bool,
    pub use_preview: bool,
    pub scalar: ScalarStyle,
}

impl Default for LayerDrawOptions {
    fn default() -> Self {
        Self {
            draw_fill: true,
            fill_color: [0.13, 0.45, 0.66, 0.95],
            draw_edges: true,
            edge_color: [0.85, 0.92, 0.97, 0.45],
            draw_nodes: false,
            node_color: [0.96, 0.80, 0.35, 0.85],
            force_edges: false,
            force_nodes: false,
            use_preview: true,
            scalar: ScalarStyle::default(),
        }
    }
}

/// Reusable staging readback buffer.
#[derive(Default)]
pub struct ReadbackRing {
    buffer: Option<wgpu::Buffer>,
    size: u64,
    width: u32,
    height: u32,
    padded_row: u32,
}

impl ReadbackRing {
    pub fn new() -> Self {
        Self::default()
    }

    fn ensure(&mut self, device: &wgpu::Device, width: u32, height: u32) -> (&wgpu::Buffer, u32) {
        let w = width.max(1);
        let h = height.max(1);
        let unpadded = w * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded = unpadded.div_ceil(align) * align;
        let needed = (padded * h) as u64;
        if self.buffer.is_none() || self.size < needed {
            self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("d3d-export-readback"),
                size: needed,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }));
            self.size = needed;
        }
        self.width = w;
        self.height = h;
        self.padded_row = padded;
        (self.buffer.as_ref().expect("readback buffer"), padded)
    }
}

struct SamplePipelines {
    fill_flat: wgpu::RenderPipeline,
    fill_scalar: wgpu::RenderPipeline,
    edges_flat: wgpu::RenderPipeline,
    edges_scalar: wgpu::RenderPipeline,
    nodes_flat: wgpu::RenderPipeline,
    points_scalar: wgpu::RenderPipeline,
    preview: wgpu::RenderPipeline,
    overlay_lines: wgpu::RenderPipeline,
    overlay_tris: wgpu::RenderPipeline,
    text: TextRenderer,
}

/// GPU point cloud resource for ASCII XYZ / scatter layers (one instanced sprite per point).
pub struct PointCloudGpuResource {
    pub origin: [f64; 2],
    pub bounds: TileAabb,
    pub point_count: usize,
    pub gpu_bytes: usize,
    pub is_geographic: bool,
    vb: wgpu::Buffer,
    ub: wgpu::Buffer,
    tile_bg: wgpu::BindGroup,
}

/// GPU vector overlay resource (uploaded once from `.pli`, `.ldb`, or `.geojson`).
/// Supports both `LineList` polylines/polygon rings and optional `PointList` markers.
pub struct PolylineGpuResource {
    pub origin: [f64; 2],
    pub bounds: TileAabb,
    pub vertex_count: u32,
    pub point_count: usize,
    pub block_count: usize,
    pub marker_count: u32,
    pub gpu_bytes: usize,
    vb: wgpu::Buffer,
    points_vb: Option<wgpu::Buffer>,
    ub: wgpu::Buffer,
    tile_bg: wgpu::BindGroup,
}

/// Per-layer GPU uniforms + LUT texture so multiple layers sharing one `MeshGpuResource`
/// draw in a single render pass with completely independent styles/colormaps/opacities.
/// Caches the last uploaded LUT key and scalar uniform bytes to skip redundant GPU writes
/// during pan/zoom.
pub struct LayerGpuUniforms {
    fill_cam_buf: wgpu::Buffer,
    fill_cam_bg: wgpu::BindGroup,
    edge_cam_buf: wgpu::Buffer,
    edge_cam_bg: wgpu::BindGroup,
    node_cam_buf: wgpu::Buffer,
    node_cam_bg: wgpu::BindGroup,
    scalar_buf: wgpu::Buffer,
    lut_tex: wgpu::Texture,
    scalar_bg: wgpu::BindGroup,
    cached_lut: std::cell::Cell<Option<(Colormap, bool)>>,
    cached_scalar: std::cell::Cell<Option<[u8; std::mem::size_of::<ScalarUniform>()]>>,
}

/// One layer draw request passed to `SceneRenderer::render_layers_to_target`.
pub enum SceneLayerDraw<'a> {
    Mesh {
        mesh: &'a MeshGpuResource,
        uniforms: &'a LayerGpuUniforms,
        opts: &'a LayerDrawOptions,
    },
    Polyline {
        polyline: &'a PolylineGpuResource,
        uniforms: &'a LayerGpuUniforms,
        color: [f32; 4],
    },
    Points {
        points: &'a PointCloudGpuResource,
        uniforms: &'a LayerGpuUniforms,
        style: &'a ScalarStyle,
        point_size: f32,
    },
}

/// Pure headless `wgpu` sparse-tile scene renderer (zero egui/window/surface dependencies).
pub struct SceneRenderer {
    camera_bgl: wgpu::BindGroupLayout,
    tile_bgl: wgpu::BindGroupLayout,
    scalar_bgl: wgpu::BindGroupLayout,
    preview_bgl: wgpu::BindGroupLayout,
    preview_sampler: wgpu::Sampler,
    preview_quad_vb: wgpu::Buffer,
    fill_cam_buf: wgpu::Buffer,
    fill_cam_bg: wgpu::BindGroup,
    edge_cam_buf: wgpu::Buffer,
    edge_cam_bg: wgpu::BindGroup,
    node_cam_buf: wgpu::Buffer,
    node_cam_bg: wgpu::BindGroup,
    scalar_buf: wgpu::Buffer,
    lut_tex: wgpu::Texture,
    scalar_bg: wgpu::BindGroup,
    pipe1: SamplePipelines,
    pipe4: SamplePipelines,
    visible_scratch: Vec<usize>,
    pub dark_theme: bool,
    pub style_updates: u64,
}

fn make_pipelines(
    device: &wgpu::Device,
    camera_bgl: &wgpu::BindGroupLayout,
    tile_bgl: &wgpu::BindGroupLayout,
    scalar_bgl: &wgpu::BindGroupLayout,
    preview_bgl: &wgpu::BindGroupLayout,
    font: Arc<Font>,
    sample_count: u32,
) -> SamplePipelines {
    let tile_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("d3d-tile-shader"),
        source: wgpu::ShaderSource::Wgsl(TILE_WGSL.into()),
    });
    let scalar_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("d3d-scalar-shader"),
        source: wgpu::ShaderSource::Wgsl(SCALAR_WGSL.into()),
    });
    let tile_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("d3d-tile-pl"),
        bind_group_layouts: &[Some(camera_bgl), Some(tile_bgl)],
        immediate_size: 0,
    });
    let scalar_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("d3d-scalar-pl"),
        bind_group_layouts: &[Some(camera_bgl), Some(tile_bgl), Some(scalar_bgl)],
        immediate_size: 0,
    });
    let pos_vb = wgpu::VertexBufferLayout {
        array_stride: 8,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x2,
            offset: 0,
            shader_location: 0,
        }],
    };
    let scalar_vb = wgpu::VertexBufferLayout {
        array_stride: 4,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32,
            offset: 0,
            shader_location: 1,
        }],
    };
    let make_flat = |label: &str, topology: wgpu::PrimitiveTopology| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&tile_pl),
            vertex: wgpu::VertexState {
                module: &tile_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(pos_vb.clone())],
            },
            primitive: wgpu::PrimitiveState {
                topology,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: sample_count,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            fragment: Some(wgpu::FragmentState {
                module: &tile_shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: TARGET_FORMAT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    let make_scalar = |label: &str, topology: wgpu::PrimitiveTopology| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&scalar_pl),
            vertex: wgpu::VertexState {
                module: &scalar_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(pos_vb.clone()), Some(scalar_vb.clone())],
            },
            primitive: wgpu::PrimitiveState {
                topology,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: sample_count,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            fragment: Some(wgpu::FragmentState {
                module: &scalar_shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: TARGET_FORMAT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    };

    let preview_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("d3d-preview-shader"),
        source: wgpu::ShaderSource::Wgsl(PREVIEW_WGSL.into()),
    });
    let preview_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("d3d-preview-pl"),
        bind_group_layouts: &[Some(camera_bgl), Some(tile_bgl), Some(preview_bgl)],
        immediate_size: 0,
    });
    let preview = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("d3d-preview-pipe"),
        layout: Some(&preview_pl),
        vertex: wgpu::VertexState {
            module: &preview_shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(pos_vb.clone())],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: sample_count,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        fragment: Some(wgpu::FragmentState {
            module: &preview_shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: TARGET_FORMAT,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });

    let overlay_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("d3d-overlay-shader"),
        source: wgpu::ShaderSource::Wgsl(OVERLAY_WGSL.into()),
    });
    let overlay_vb = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<ScreenVert>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 8,
                shader_location: 1,
            },
        ],
    };
    let make_overlay = |label: &str, topology: wgpu::PrimitiveTopology| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: None,
            vertex: wgpu::VertexState {
                module: &overlay_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(overlay_vb.clone())],
            },
            primitive: wgpu::PrimitiveState {
                topology,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: sample_count,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            fragment: Some(wgpu::FragmentState {
                module: &overlay_shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: TARGET_FORMAT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    };

    let point_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("d3d-point-shader"),
        source: wgpu::ShaderSource::Wgsl(POINT_WGSL.into()),
    });
    let point_vb = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<PointVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32,
                offset: 8,
                shader_location: 1,
            },
        ],
    };
    let points_scalar = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("d3d-points-scalar"),
        layout: Some(&scalar_pl),
        vertex: wgpu::VertexState {
            module: &point_shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(point_vb)],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: sample_count,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        fragment: Some(wgpu::FragmentState {
            module: &point_shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: TARGET_FORMAT,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });

    SamplePipelines {
        fill_flat: make_flat("d3d-fill-flat", wgpu::PrimitiveTopology::TriangleList),
        fill_scalar: make_scalar("d3d-fill-scalar", wgpu::PrimitiveTopology::TriangleList),
        edges_flat: make_flat("d3d-edges-flat", wgpu::PrimitiveTopology::LineList),
        edges_scalar: make_scalar("d3d-edges-scalar", wgpu::PrimitiveTopology::LineList),
        nodes_flat: make_flat("d3d-nodes-flat", wgpu::PrimitiveTopology::PointList),
        points_scalar,
        preview,
        overlay_lines: make_overlay("d3d-overlay-lines", wgpu::PrimitiveTopology::LineList),
        overlay_tris: make_overlay("d3d-overlay-tris", wgpu::PrimitiveTopology::TriangleList),
        text: TextRenderer::new_for_target(device, sample_count, font),
    }
}

fn uniform_bgl(device: &wgpu::Device, label: &str) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    })
}

fn make_cam_buf(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    label: &str,
) -> (wgpu::Buffer, wgpu::BindGroup) {
    let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: bytemuck::bytes_of(&CameraUniform {
            viewport_scale: [1.0, 1.0, 1.0, 0.0],
            color: [1.0, 1.0, 1.0, 1.0],
        }),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout: bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: buf.as_entire_binding(),
        }],
    });
    (buf, bg)
}

impl SceneRenderer {
    pub fn new(device: &wgpu::Device) -> Self {
        let font = load_inter_font();
        let camera_bgl = uniform_bgl(device, "d3d-camera-bgl");
        let tile_bgl = uniform_bgl(device, "d3d-tile-bgl");
        let preview_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("d3d-preview-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let scalar_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("d3d-scalar-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let preview_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("d3d-preview-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let lut_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("d3d-lut-tex"),
            size: wgpu::Extent3d {
                width: LUT_SIZE as u32,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: TARGET_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let lut_view = lut_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let scalar_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("d3d-scalar-ub"),
            contents: bytemuck::bytes_of(&ScalarUniform {
                range: [-10.0, 2.0, 0.24, 1.0],
                flags: [0, 1, 1, 0],
                nan_color: [0.33, 0.37, 0.41, 1.0],
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let scalar_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("d3d-scalar-bg"),
            layout: &scalar_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: scalar_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&preview_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&lut_view),
                },
            ],
        });
        let quad: [[f32; 2]; 6] = [
            [-1.0, -1.0],
            [1.0, -1.0],
            [1.0, 1.0],
            [-1.0, -1.0],
            [1.0, 1.0],
            [-1.0, 1.0],
        ];
        let preview_quad_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("d3d-preview-quad"),
            contents: bytemuck::cast_slice(&quad),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let (fill_cam_buf, fill_cam_bg) = make_cam_buf(device, &camera_bgl, "d3d-fill-cam");
        let (edge_cam_buf, edge_cam_bg) = make_cam_buf(device, &camera_bgl, "d3d-edge-cam");
        let (node_cam_buf, node_cam_bg) = make_cam_buf(device, &camera_bgl, "d3d-node-cam");
        let pipe1 = make_pipelines(
            device,
            &camera_bgl,
            &tile_bgl,
            &scalar_bgl,
            &preview_bgl,
            font.clone(),
            1,
        );
        let pipe4 = make_pipelines(
            device,
            &camera_bgl,
            &tile_bgl,
            &scalar_bgl,
            &preview_bgl,
            font,
            4,
        );
        Self {
            camera_bgl,
            tile_bgl,
            scalar_bgl,
            preview_bgl,
            preview_sampler,
            preview_quad_vb,
            fill_cam_buf,
            fill_cam_bg,
            edge_cam_buf,
            edge_cam_bg,
            node_cam_buf,
            node_cam_bg,
            scalar_buf,
            lut_tex,
            scalar_bg,
            pipe1,
            pipe4,
            visible_scratch: Vec::with_capacity(256),
            dark_theme: true,
            style_updates: 0,
        }
    }

    /// Allocates independent GPU uniform buffers + 256×1 LUT texture for one layer.
    pub fn create_layer_uniforms(&self, device: &wgpu::Device) -> LayerGpuUniforms {
        let lut_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("d3d-layer-lut"),
            size: wgpu::Extent3d {
                width: LUT_SIZE as u32,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: TARGET_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let lut_view = lut_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let scalar_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("d3d-layer-scalar-ub"),
            contents: bytemuck::bytes_of(&ScalarUniform {
                range: [-10.0, 2.0, 0.24, 1.0],
                flags: [0, 1, 1, 0],
                nan_color: [0.33, 0.37, 0.41, 1.0],
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let scalar_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("d3d-layer-scalar-bg"),
            layout: &self.scalar_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: scalar_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.preview_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&lut_view),
                },
            ],
        });
        let (fill_cam_buf, fill_cam_bg) = make_cam_buf(device, &self.camera_bgl, "d3d-lfill-cam");
        let (edge_cam_buf, edge_cam_bg) = make_cam_buf(device, &self.camera_bgl, "d3d-ledge-cam");
        let (node_cam_buf, node_cam_bg) = make_cam_buf(device, &self.camera_bgl, "d3d-lnode-cam");
        LayerGpuUniforms {
            fill_cam_buf,
            fill_cam_bg,
            edge_cam_buf,
            edge_cam_bg,
            node_cam_buf,
            node_cam_bg,
            scalar_buf,
            lut_tex,
            scalar_bg,
            cached_lut: std::cell::Cell::new(None),
            cached_scalar: std::cell::Cell::new(None),
        }
    }

    /// Uploads a `.pli` polyline overlay as a `LineList` relative to its bbox center (f64→f32).
    pub fn create_polyline_resource(
        &self,
        device: &wgpu::Device,
        pli: &d3d_core::pli::PliFile,
        is_geographic: bool,
    ) -> PolylineGpuResource {
        let lines: Vec<Vec<[f64; 2]>> = pli
            .polylines
            .iter()
            .map(|b| b.points.iter().map(|p| [p[0], p[1]]).collect())
            .collect();
        self.create_overlay_resource(device, &lines, &[], is_geographic)
    }

    /// Uploads a general vector overlay (lines/polygon rings + point markers) relative to
    /// its bbox center (`f64` → `f32`) for crisp Web Mercator / projected rendering.
    pub fn create_overlay_resource(
        &self,
        device: &wgpu::Device,
        polylines: &[Vec<[f64; 2]>],
        points: &[[f64; 2]],
        is_geographic: bool,
    ) -> PolylineGpuResource {
        let project = |p: [f64; 2]| {
            if is_geographic {
                d3d_core::geo::web_mercator_xy(p[0], p[1])
            } else {
                p
            }
        };
        let mut bounds = TileAabb::empty();
        let mut blocks: Vec<Vec<[f64; 2]>> = Vec::with_capacity(polylines.len());
        let mut point_count = 0usize;
        for b in polylines {
            let mut pts = Vec::with_capacity(b.len());
            for &p in b {
                let xy = project(p);
                if xy[0].is_finite() && xy[1].is_finite() {
                    bounds.include(xy[0], xy[1]);
                    pts.push(xy);
                    point_count += 1;
                }
            }
            if !pts.is_empty() {
                blocks.push(pts);
            }
        }
        let mut projected_pts: Vec<[f64; 2]> = Vec::with_capacity(points.len());
        for &p in points {
            let xy = project(p);
            if xy[0].is_finite() && xy[1].is_finite() {
                bounds.include(xy[0], xy[1]);
                projected_pts.push(xy);
            }
        }
        point_count += projected_pts.len();

        if !bounds.is_valid() {
            bounds = TileAabb {
                min_x: 0.0,
                min_y: 0.0,
                max_x: 1.0,
                max_y: 1.0,
            };
        }
        let origin = bounds.center();
        let mut verts: Vec<[f32; 2]> = Vec::new();
        for pts in blocks {
            for w in pts.windows(2) {
                verts.push([(w[0][0] - origin[0]) as f32, (w[0][1] - origin[1]) as f32]);
                verts.push([(w[1][0] - origin[0]) as f32, (w[1][1] - origin[1]) as f32]);
            }
        }
        let line_vert_count = verts.len() as u32;
        if verts.is_empty() {
            verts.push([0.0, 0.0]);
            verts.push([0.0, 0.0]);
        }
        let mut gpu_bytes = std::mem::size_of_val(verts.as_slice());
        let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("d3d-pli-vb"),
            contents: bytemuck::cast_slice(&verts),
            usage: wgpu::BufferUsages::VERTEX,
        });

        let (points_vb, marker_count) = if projected_pts.is_empty() {
            (None, 0u32)
        } else {
            let pverts: Vec<[f32; 2]> = projected_pts
                .iter()
                .map(|p| [(p[0] - origin[0]) as f32, (p[1] - origin[1]) as f32])
                .collect();
            gpu_bytes += std::mem::size_of_val(pverts.as_slice());
            let pbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("d3d-overlay-pts-vb"),
                contents: bytemuck::cast_slice(&pverts),
                usage: wgpu::BufferUsages::VERTEX,
            });
            (Some(pbuf), pverts.len() as u32)
        };

        let ub = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("d3d-pli-ub"),
            contents: bytemuck::bytes_of(&TileUniform {
                rel_origin: [0.0, 0.0],
                half_size: [1.0, 1.0],
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let tile_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("d3d-pli-bg"),
            layout: &self.tile_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: ub.as_entire_binding(),
            }],
        });
        PolylineGpuResource {
            origin,
            bounds,
            vertex_count: line_vert_count,
            point_count,
            block_count: polylines.len(),
            marker_count,
            gpu_bytes,
            vb,
            points_vb,
            ub,
            tile_bg,
        }
    }

    /// Uploads an ASCII XYZ point cloud as one instanced point-sprite buffer (no binning/mesh).
    pub fn create_point_cloud_resource(
        &self,
        device: &wgpu::Device,
        points: &[[f64; 3]],
        is_geographic: bool,
    ) -> PointCloudGpuResource {
        let mut bounds = TileAabb::empty();
        for p in points {
            if !p[0].is_finite() || !p[1].is_finite() || !p[2].is_finite() {
                continue;
            }
            let xy = if is_geographic {
                d3d_core::geo::web_mercator_xy(p[0], p[1])
            } else {
                [p[0], p[1]]
            };
            if xy[0].is_finite() && xy[1].is_finite() {
                bounds.include(xy[0], xy[1]);
            }
        }
        if !bounds.is_valid() {
            bounds = TileAabb {
                min_x: 0.0,
                min_y: 0.0,
                max_x: 1.0,
                max_y: 1.0,
            };
        }
        let origin = bounds.center();
        let mut verts: Vec<PointVertex> = Vec::with_capacity(points.len());
        for p in points {
            if !p[0].is_finite() || !p[1].is_finite() || !p[2].is_finite() {
                continue;
            }
            let xy = if is_geographic {
                d3d_core::geo::web_mercator_xy(p[0], p[1])
            } else {
                [p[0], p[1]]
            };
            if xy[0].is_finite() && xy[1].is_finite() {
                verts.push(PointVertex {
                    pos: [(xy[0] - origin[0]) as f32, (xy[1] - origin[1]) as f32],
                    scalar: p[2] as f32,
                });
            }
        }
        let point_count = verts.len();
        if verts.is_empty() {
            verts.push(PointVertex {
                pos: [0.0, 0.0],
                scalar: 0.0,
            });
        }
        let gpu_bytes = std::mem::size_of_val(verts.as_slice());
        let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("d3d-points-vb"),
            contents: bytemuck::cast_slice(&verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let ub = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("d3d-points-ub"),
            contents: bytemuck::bytes_of(&TileUniform {
                rel_origin: [0.0, 0.0],
                half_size: [2.0, 0.0],
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let tile_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("d3d-points-bg"),
            layout: &self.tile_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: ub.as_entire_binding(),
            }],
        });
        PointCloudGpuResource {
            origin,
            bounds,
            point_count,
            gpu_bytes,
            is_geographic,
            vb,
            ub,
            tile_bg,
        }
    }

    /// Renders multiple mesh & polyline layers bottom→top in a single render pass with
    /// completely independent colormaps/ranges/stretches/opacities, plus optional highlighted
    /// face outline (in display coordinates) and renderer-owned overlays.
    #[allow(clippy::too_many_arguments)]
    pub fn render_layers_to_target(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &OffscreenTarget,
        clear: wgpu::Color,
        layers: &[SceneLayerDraw<'_>],
        camera: &Camera2D,
        quality: QualityDecision,
        overlays: &OverlayConfig,
        active_style: Option<&ScalarStyle>,
        highlight_polygon_world: Option<&[[f64; 2]]>,
    ) -> FrameStats {
        let (encoder, stats) = self.encode_layers(
            device,
            queue,
            target,
            clear,
            layers,
            camera,
            quality,
            overlays,
            active_style,
            highlight_polygon_world,
        );
        queue.submit(Some(encoder.finish()));
        stats
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_layers_to_image(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layers: &[SceneLayerDraw<'_>],
        camera: &Camera2D,
        quality: QualityDecision,
        overlays: &OverlayConfig,
        active_style: Option<&ScalarStyle>,
        out_size: (u32, u32),
        clear: wgpu::Color,
    ) -> Result<(Vec<u8>, FrameStats), RenderError> {
        let (w, h) = (out_size.0.max(1), out_size.1.max(1));
        let target = OffscreenTarget::new(device, w, h, quality.sample_count);
        let mut readback = ReadbackRing::new();
        let (mut encoder, stats) = self.encode_layers(
            device,
            queue,
            &target,
            clear,
            layers,
            camera,
            quality,
            overlays,
            active_style,
            None,
        );
        let (buf, padded) = readback.ensure(device, w, h);
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: target.final_texture(),
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));
        let rgba = readback_rgba(device, buf, w, h, padded)?;
        Ok((rgba, stats))
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_layers(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &OffscreenTarget,
        clear: wgpu::Color,
        layers: &[SceneLayerDraw<'_>],
        camera: &Camera2D,
        quality: QualityDecision,
        overlays: &OverlayConfig,
        active_style: Option<&ScalarStyle>,
        highlight_polygon_world: Option<&[[f64; 2]]>,
    ) -> (wgpu::CommandEncoder, FrameStats) {
        let vw = target.width.max(1) as f32;
        let vh = target.height.max(1) as f32;
        let ppm = camera.pixels_per_meter;
        let view_bounds = camera.visible_bounds(vw as f64, vh as f64);

        let mut stats = FrameStats {
            sample_count: target.sample_count,
            ..Default::default()
        };
        let mut is_geo = false;
        // Pre-compute visible tile indices per mesh layer and upload all uniforms before pass.
        let mut layer_vis: Vec<Vec<usize>> = Vec::with_capacity(layers.len());
        let mut layer_use_preview: Vec<bool> = Vec::with_capacity(layers.len());
        for item in layers {
            match item {
                SceneLayerDraw::Mesh {
                    mesh,
                    uniforms,
                    opts,
                } => {
                    is_geo |= mesh.is_geographic;
                    if opts.scalar.active {
                        self.upload_scalar_to_layer(queue, uniforms, &opts.scalar);
                    }
                    queue.write_buffer(
                        &uniforms.fill_cam_buf,
                        0,
                        bytemuck::bytes_of(&CameraUniform {
                            viewport_scale: [vw, vh, ppm as f32, 0.0],
                            color: [
                                opts.fill_color[0],
                                opts.fill_color[1],
                                opts.fill_color[2],
                                if opts.scalar.active {
                                    opts.scalar.opacity
                                } else {
                                    opts.fill_color[3]
                                },
                            ],
                        }),
                    );
                    queue.write_buffer(
                        &uniforms.edge_cam_buf,
                        0,
                        bytemuck::bytes_of(&CameraUniform {
                            viewport_scale: [vw, vh, ppm as f32, 0.0],
                            color: opts.edge_color,
                        }),
                    );
                    queue.write_buffer(
                        &uniforms.node_cam_buf,
                        0,
                        bytemuck::bytes_of(&CameraUniform {
                            viewport_scale: [vw, vh, ppm as f32, 0.0],
                            color: opts.node_color,
                        }),
                    );
                    let mut vis = Vec::new();
                    mesh.bvh.query_visible(&view_bounds, &mut vis);
                    let use_prev = opts.use_preview
                        && (!opts.scalar.active || opts.scalar.domain == ScalarLocation::Node)
                        && (!mesh.is_fully_uploaded()
                            || (mesh.global_median_edge_m * ppm) < quality.preview_cell_px);
                    if use_prev {
                        let rel = camera.tile_rel_origin(mesh.bounds.center());
                        queue.write_buffer(
                            &mesh.preview_ub,
                            0,
                            bytemuck::bytes_of(&TileUniform {
                                rel_origin: rel,
                                half_size: [
                                    (mesh.bounds.width() * 0.5) as f32,
                                    (mesh.bounds.height() * 0.5) as f32,
                                ],
                            }),
                        );
                    }
                    for &ti in &vis {
                        if let Some(tile) = &mesh.tiles[ti] {
                            let rel = camera.tile_rel_origin(tile.origin);
                            queue.write_buffer(
                                &tile.uniform_buf,
                                0,
                                bytemuck::bytes_of(&TileUniform {
                                    rel_origin: rel,
                                    half_size: [1.0, 1.0],
                                }),
                            );
                        }
                    }
                    stats.visible_tiles += vis.len();
                    stats.total_tiles += mesh.total_tiles;
                    stats.uploaded_tiles += mesh.uploaded_tiles();
                    stats.geom_uploads_since_style += mesh.geometry_uploads_since_style;
                    stats.used_preview |= use_prev;
                    layer_vis.push(vis);
                    layer_use_preview.push(use_prev);
                }
                SceneLayerDraw::Polyline {
                    polyline,
                    uniforms,
                    color,
                } => {
                    queue.write_buffer(
                        &uniforms.edge_cam_buf,
                        0,
                        bytemuck::bytes_of(&CameraUniform {
                            viewport_scale: [vw, vh, ppm as f32, 0.0],
                            color: *color,
                        }),
                    );
                    let rel = camera.tile_rel_origin(polyline.origin);
                    queue.write_buffer(
                        &polyline.ub,
                        0,
                        bytemuck::bytes_of(&TileUniform {
                            rel_origin: rel,
                            half_size: [1.0, 1.0],
                        }),
                    );
                    layer_vis.push(Vec::new());
                    layer_use_preview.push(false);
                }
                SceneLayerDraw::Points {
                    points,
                    uniforms,
                    style,
                    point_size,
                } => {
                    is_geo |= points.is_geographic;
                    self.upload_scalar_to_layer(queue, uniforms, style);
                    queue.write_buffer(
                        &uniforms.fill_cam_buf,
                        0,
                        bytemuck::bytes_of(&CameraUniform {
                            viewport_scale: [vw, vh, ppm as f32, 0.0],
                            color: [1.0, 1.0, 1.0, 1.0],
                        }),
                    );
                    let rel = camera.tile_rel_origin(points.origin);
                    queue.write_buffer(
                        &points.ub,
                        0,
                        bytemuck::bytes_of(&TileUniform {
                            rel_origin: rel,
                            half_size: [point_size.max(1.0), 0.0],
                        }),
                    );
                    layer_vis.push(Vec::new());
                    layer_use_preview.push(false);
                }
            }
        }

        let pipes = if target.sample_count == 4 {
            &self.pipe4
        } else {
            &self.pipe1
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("d3d-layers-encoder"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("d3d-layers-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.color_view,
                    depth_slice: None,
                    resolve_target: target.resolve_view.as_ref(),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            for (idx, item) in layers.iter().enumerate() {
                match item {
                    SceneLayerDraw::Mesh {
                        mesh,
                        uniforms,
                        opts,
                    } => {
                        let vis = &layer_vis[idx];
                        let use_prev = layer_use_preview[idx];
                        if use_prev && opts.draw_fill && opts.scalar.domain != ScalarLocation::Edge
                        {
                            pass.set_pipeline(&pipes.preview);
                            pass.set_bind_group(0, &uniforms.fill_cam_bg, &[]);
                            pass.set_bind_group(1, &mesh.preview_tile_bg, &[]);
                            pass.set_bind_group(2, &mesh.preview_bg, &[]);
                            pass.set_vertex_buffer(0, self.preview_quad_vb.slice(..));
                            pass.draw(0..6, 0..1);
                        } else if opts.draw_fill && opts.scalar.domain != ScalarLocation::Edge {
                            if opts.scalar.active && opts.scalar.domain == ScalarLocation::Face {
                                pass.set_pipeline(&pipes.fill_scalar);
                                pass.set_bind_group(0, &uniforms.fill_cam_bg, &[]);
                                pass.set_bind_group(2, &uniforms.scalar_bg, &[]);
                                for &ti in vis {
                                    if let Some(tile) = &mesh.tiles[ti]
                                        && let (Some((fpos, vcount)), Some(fscalar)) =
                                            (&tile.face_corner_vb, &tile.face_scalar_vb)
                                    {
                                        pass.set_bind_group(1, &tile.bind_group, &[]);
                                        pass.set_vertex_buffer(0, fpos.slice(..));
                                        pass.set_vertex_buffer(1, fscalar.slice(..));
                                        pass.draw(0..*vcount, 0..1);
                                        stats.triangles_submitted += (*vcount / 3) as u64;
                                    }
                                }
                            } else if opts.scalar.active
                                && opts.scalar.domain == ScalarLocation::Node
                            {
                                pass.set_pipeline(&pipes.fill_scalar);
                                pass.set_bind_group(0, &uniforms.fill_cam_bg, &[]);
                                pass.set_bind_group(2, &uniforms.scalar_bg, &[]);
                                for &ti in vis {
                                    if let Some(tile) = &mesh.tiles[ti]
                                        && let Some((ref ib, count)) = tile.tri_ib
                                    {
                                        pass.set_bind_group(1, &tile.bind_group, &[]);
                                        pass.set_vertex_buffer(0, tile.vb.slice(..));
                                        pass.set_vertex_buffer(1, tile.node_scalar_vb.slice(..));
                                        pass.set_index_buffer(
                                            ib.slice(..),
                                            wgpu::IndexFormat::Uint32,
                                        );
                                        pass.draw_indexed(0..count, 0, 0..1);
                                        stats.triangles_submitted += (count / 3) as u64;
                                    }
                                }
                            } else {
                                pass.set_pipeline(&pipes.fill_flat);
                                pass.set_bind_group(0, &uniforms.fill_cam_bg, &[]);
                                for &ti in vis {
                                    if let Some(tile) = &mesh.tiles[ti]
                                        && let Some((ref ib, count)) = tile.tri_ib
                                    {
                                        pass.set_bind_group(1, &tile.bind_group, &[]);
                                        pass.set_vertex_buffer(0, tile.vb.slice(..));
                                        pass.set_index_buffer(
                                            ib.slice(..),
                                            wgpu::IndexFormat::Uint32,
                                        );
                                        pass.draw_indexed(0..count, 0, 0..1);
                                        stats.triangles_submitted += (count / 3) as u64;
                                    }
                                }
                            }
                        }

                        let edge_scalar_mode =
                            opts.scalar.active && opts.scalar.domain == ScalarLocation::Edge;
                        if opts.draw_edges || edge_scalar_mode {
                            let mut any_eligible = false;
                            if edge_scalar_mode {
                                pass.set_pipeline(&pipes.edges_scalar);
                                pass.set_bind_group(0, &uniforms.edge_cam_bg, &[]);
                                pass.set_bind_group(2, &uniforms.scalar_bg, &[]);
                            } else {
                                pass.set_pipeline(&pipes.edges_flat);
                                pass.set_bind_group(0, &uniforms.edge_cam_bg, &[]);
                            }
                            for &ti in vis {
                                if let Some(tile) = &mesh.tiles[ti] {
                                    let eligible = opts.force_edges
                                        || tile.edge_len_p90_m * ppm >= quality.edge_px_threshold;
                                    if !eligible {
                                        continue;
                                    }
                                    any_eligible = true;
                                    if edge_scalar_mode {
                                        if let (Some((epos, vcount)), Some(escalar)) =
                                            (&tile.edge_pos_vb, &tile.edge_scalar_vb)
                                        {
                                            pass.set_bind_group(1, &tile.bind_group, &[]);
                                            pass.set_vertex_buffer(0, epos.slice(..));
                                            pass.set_vertex_buffer(1, escalar.slice(..));
                                            pass.draw(0..*vcount, 0..1);
                                            stats.lines_submitted += (*vcount / 2) as u64;
                                            stats.drew_edges = true;
                                        }
                                    } else if let Some((ref ib, count)) = tile.edge_ib {
                                        pass.set_bind_group(1, &tile.bind_group, &[]);
                                        pass.set_vertex_buffer(0, tile.vb.slice(..));
                                        pass.set_index_buffer(
                                            ib.slice(..),
                                            wgpu::IndexFormat::Uint32,
                                        );
                                        pass.draw_indexed(0..count, 0, 0..1);
                                        stats.lines_submitted += (count / 2) as u64;
                                        stats.drew_edges = true;
                                    }
                                }
                            }
                            if !any_eligible && !vis.is_empty() && edge_scalar_mode {
                                stats.edges_lod_hidden = true;
                            }
                        }

                        if opts.draw_nodes {
                            pass.set_pipeline(&pipes.nodes_flat);
                            pass.set_bind_group(0, &uniforms.node_cam_bg, &[]);
                            for &ti in vis {
                                if let Some(tile) = &mesh.tiles[ti]
                                    && (opts.force_nodes
                                        || tile.node_spacing_median_m * ppm
                                            >= quality.node_px_threshold)
                                {
                                    pass.set_bind_group(1, &tile.bind_group, &[]);
                                    pass.set_vertex_buffer(0, tile.vb.slice(..));
                                    pass.draw(0..tile.vertex_count, 0..1);
                                    stats.drew_nodes = true;
                                }
                            }
                        }
                    }
                    SceneLayerDraw::Polyline {
                        polyline, uniforms, ..
                    } => {
                        if polyline.bounds.intersects(&view_bounds) {
                            if polyline.vertex_count > 0 {
                                pass.set_pipeline(&pipes.edges_flat);
                                pass.set_bind_group(0, &uniforms.edge_cam_bg, &[]);
                                pass.set_bind_group(1, &polyline.tile_bg, &[]);
                                pass.set_vertex_buffer(0, polyline.vb.slice(..));
                                pass.draw(0..polyline.vertex_count, 0..1);
                                stats.lines_submitted += (polyline.vertex_count / 2) as u64;
                            }
                            if let Some(pvb) = &polyline.points_vb
                                && polyline.marker_count > 0
                            {
                                pass.set_pipeline(&pipes.nodes_flat);
                                pass.set_bind_group(0, &uniforms.edge_cam_bg, &[]);
                                pass.set_bind_group(1, &polyline.tile_bg, &[]);
                                pass.set_vertex_buffer(0, pvb.slice(..));
                                pass.draw(0..polyline.marker_count, 0..1);
                                stats.drew_nodes = true;
                            }
                        }
                    }
                    SceneLayerDraw::Points {
                        points, uniforms, ..
                    } => {
                        if points.point_count > 0 && points.bounds.intersects(&view_bounds) {
                            pass.set_pipeline(&pipes.points_scalar);
                            pass.set_bind_group(0, &uniforms.fill_cam_bg, &[]);
                            pass.set_bind_group(1, &points.tile_bg, &[]);
                            pass.set_bind_group(2, &uniforms.scalar_bg, &[]);
                            pass.set_vertex_buffer(0, points.vb.slice(..));
                            pass.draw(0..6, 0..points.point_count as u32);
                            stats.points_submitted += points.point_count as u64;
                            stats.drew_nodes = true;
                        }
                    }
                }
            }

            // Selected face highlight outline (M4b picking).
            if let Some(poly) = highlight_polygon_world
                && poly.len() >= 3
            {
                let to_ndc =
                    |x: f32, y: f32| -> [f32; 2] { [x / vw * 2.0 - 1.0, 1.0 - y / vh * 2.0] };
                let col = if self.dark_theme {
                    [1.0, 0.72, 0.30, 1.0]
                } else {
                    [0.85, 0.47, 0.02, 1.0]
                };
                let mut hv = Vec::with_capacity(poly.len() * 2);
                for i in 0..poly.len() {
                    let a = camera.world_to_screen(poly[i], vw as f64, vh as f64);
                    let b =
                        camera.world_to_screen(poly[(i + 1) % poly.len()], vw as f64, vh as f64);
                    hv.push(ScreenVert {
                        pos: to_ndc(a[0] as f32, a[1] as f32),
                        color: col,
                    });
                    hv.push(ScreenVert {
                        pos: to_ndc(b[0] as f32, b[1] as f32),
                        color: col,
                    });
                }
                let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("d3d-highlight-vb"),
                    contents: bytemuck::cast_slice(&hv),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                pass.set_pipeline(&pipes.overlay_lines);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.draw(0..hv.len() as u32, 0..1);
            }

            let fallback_style = ScalarStyle::default();
            let style = active_style.unwrap_or(&fallback_style);
            self.draw_overlays(
                device,
                queue,
                &mut pass,
                pipes,
                camera,
                is_geo,
                overlays,
                style,
                target.width,
                target.height,
            );
        }
        (encoder, stats)
    }

    fn upload_scalar_to_layer(
        &mut self,
        queue: &wgpu::Queue,
        uniforms: &LayerGpuUniforms,
        style: &ScalarStyle,
    ) {
        let lut_key = (style.colormap, style.reverse);
        if uniforms.cached_lut.get() != Some(lut_key) {
            let lut = build_lut_rgba(lut_key.0, lut_key.1);
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &uniforms.lut_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &lut,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some((LUT_SIZE * 4) as u32),
                    rows_per_image: Some(1),
                },
                wgpu::Extent3d {
                    width: LUT_SIZE as u32,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            uniforms.cached_lut.set(Some(lut_key));
        }
        let stretch_code = match style.stretch {
            Stretch::Linear => 0u32,
            Stretch::Symlog => 1u32,
            Stretch::Power => 2u32,
        };
        let lt = symlog_linthresh(style.range_min, style.range_max) as f32;
        let u = ScalarUniform {
            range: [
                style.range_min as f32,
                style.range_max as f32,
                lt,
                style.opacity.clamp(0.0, 1.0),
            ],
            flags: [
                stretch_code,
                u32::from(style.clip),
                u32::from(style.show_nan_swatch),
                0,
            ],
            nan_color: [
                style.nan_color[0],
                style.nan_color[1],
                style.nan_color[2],
                1.0,
            ],
        };
        let mut raw = [0u8; std::mem::size_of::<ScalarUniform>()];
        raw.copy_from_slice(bytemuck::bytes_of(&u));
        if uniforms.cached_scalar.get() != Some(raw) {
            queue.write_buffer(&uniforms.scalar_buf, 0, &raw);
            uniforms.cached_scalar.set(Some(raw));
            self.style_updates += 1;
        }
    }

    /// Uploads only the 256×1 LUT texture and `ScalarUniform` (zero geometry writes).
    pub fn apply_scalar_style(&mut self, queue: &wgpu::Queue, style: &ScalarStyle) {
        let lut = build_lut_rgba(style.colormap, style.reverse);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.lut_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &lut,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some((LUT_SIZE * 4) as u32),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: LUT_SIZE as u32,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let stretch_code = match style.stretch {
            Stretch::Linear => 0u32,
            Stretch::Symlog => 1u32,
            Stretch::Power => 2u32,
        };
        let lt = symlog_linthresh(style.range_min, style.range_max) as f32;
        queue.write_buffer(
            &self.scalar_buf,
            0,
            bytemuck::bytes_of(&ScalarUniform {
                range: [
                    style.range_min as f32,
                    style.range_max as f32,
                    lt,
                    style.opacity.clamp(0.0, 1.0),
                ],
                flags: [
                    stretch_code,
                    u32::from(style.clip),
                    u32::from(style.show_nan_swatch),
                    0,
                ],
                nan_color: [
                    style.nan_color[0],
                    style.nan_color[1],
                    style.nan_color[2],
                    1.0,
                ],
            }),
        );
        self.style_updates += 1;
    }

    pub fn create_mesh_resource(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cpu: MeshCpuTiles,
    ) -> MeshGpuResource {
        let mip_count = cpu.preview.mips.len() as u32;
        let preview_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("d3d-preview-tex"),
            size: wgpu::Extent3d {
                width: cpu.preview.width.max(1),
                height: cpu.preview.height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: mip_count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: TARGET_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let mut preview_bytes = 0usize;
        for (level, (mw, mh, data)) in cpu.preview.mips.iter().enumerate() {
            preview_bytes += data.len();
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &preview_tex,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(mw * 4),
                    rows_per_image: Some(*mh),
                },
                wgpu::Extent3d {
                    width: *mw,
                    height: *mh,
                    depth_or_array_layers: 1,
                },
            );
        }
        let preview_view = preview_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let preview_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("d3d-preview-bg"),
            layout: &self.preview_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Sampler(&self.preview_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&preview_view),
                },
            ],
        });
        let preview_ub = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("d3d-preview-ub"),
            contents: bytemuck::bytes_of(&TileUniform {
                rel_origin: [0.0, 0.0],
                half_size: [
                    (cpu.preview.bounds.width() * 0.5) as f32,
                    (cpu.preview.bounds.height() * 0.5) as f32,
                ],
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let preview_tile_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("d3d-preview-tile-bg"),
            layout: &self.tile_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: preview_ub.as_entire_binding(),
            }],
        });

        let preview_w = cpu.preview.width;
        let preview_h = cpu.preview.height;
        let preview_mean_scalar = cpu.preview.mean_scalar.clone();
        let preview_coverage = cpu.preview.coverage.clone();
        let total_tiles = cpu.tiles.len();
        let tiles = (0..total_tiles).map(|_| None).collect();
        let pick_samples = sample_face_centroids(&cpu, 256);
        MeshGpuResource {
            bounds: cpu.bounds,
            bvh: cpu.bvh.clone(),
            node_count: cpu.node_count,
            face_count: cpu.face_count,
            edge_count: cpu.edge_count,
            global_median_edge_m: cpu.global_median_edge_m,
            is_geographic: cpu.is_geographic,
            total_tiles,
            tiles,
            pending_cpu: Some(cpu),
            next_upload_idx: 0,
            preview_w,
            preview_h,
            preview_mean_scalar,
            preview_coverage,
            preview_bg,
            preview_ub,
            preview_tile_bg,
            preview_tex,
            gpu_bytes: preview_bytes,
            geometry_uploads_since_style: 0,
            scalar_slice_uploads: 0,
            last_node_scalar: None,
            last_face_scalar: None,
            last_edge_scalar: None,
            pick_samples,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_mesh(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &OffscreenTarget,
        clear: wgpu::Color,
        mesh: &MeshGpuResource,
        camera: &Camera2D,
        opts: &LayerDrawOptions,
        quality: QualityDecision,
        overlays: &OverlayConfig,
    ) -> (wgpu::CommandEncoder, FrameStats) {
        let vw = target.width.max(1) as f32;
        let vh = target.height.max(1) as f32;
        let ppm = camera.pixels_per_meter;
        if opts.scalar.active {
            self.apply_scalar_style(queue, &opts.scalar);
        }
        let pipes = if target.sample_count == 4 {
            &self.pipe4
        } else {
            &self.pipe1
        };

        queue.write_buffer(
            &self.fill_cam_buf,
            0,
            bytemuck::bytes_of(&CameraUniform {
                viewport_scale: [vw, vh, ppm as f32, 0.0],
                color: [
                    opts.fill_color[0],
                    opts.fill_color[1],
                    opts.fill_color[2],
                    if opts.scalar.active {
                        opts.scalar.opacity
                    } else {
                        opts.fill_color[3]
                    },
                ],
            }),
        );
        queue.write_buffer(
            &self.edge_cam_buf,
            0,
            bytemuck::bytes_of(&CameraUniform {
                viewport_scale: [vw, vh, ppm as f32, 0.0],
                color: opts.edge_color,
            }),
        );
        queue.write_buffer(
            &self.node_cam_buf,
            0,
            bytemuck::bytes_of(&CameraUniform {
                viewport_scale: [vw, vh, ppm as f32, 0.0],
                color: opts.node_color,
            }),
        );

        let view_bounds = camera.visible_bounds(vw as f64, vh as f64);
        mesh.bvh
            .query_visible(&view_bounds, &mut self.visible_scratch);

        let use_preview = opts.use_preview
            && (!opts.scalar.active || opts.scalar.domain == ScalarLocation::Node)
            && (!mesh.is_fully_uploaded()
                || (mesh.global_median_edge_m * ppm) < quality.preview_cell_px);
        if use_preview {
            let rel = camera.tile_rel_origin(mesh.bounds.center());
            queue.write_buffer(
                &mesh.preview_ub,
                0,
                bytemuck::bytes_of(&TileUniform {
                    rel_origin: rel,
                    half_size: [
                        (mesh.bounds.width() * 0.5) as f32,
                        (mesh.bounds.height() * 0.5) as f32,
                    ],
                }),
            );
        }
        for &ti in &self.visible_scratch {
            if let Some(tile) = &mesh.tiles[ti] {
                let rel = camera.tile_rel_origin(tile.origin);
                queue.write_buffer(
                    &tile.uniform_buf,
                    0,
                    bytemuck::bytes_of(&TileUniform {
                        rel_origin: rel,
                        half_size: [1.0, 1.0],
                    }),
                );
            }
        }

        let mut stats = FrameStats {
            visible_tiles: self.visible_scratch.len(),
            total_tiles: mesh.total_tiles,
            uploaded_tiles: mesh.uploaded_tiles(),
            used_preview: use_preview,
            sample_count: target.sample_count,
            gpu_bytes: mesh.gpu_bytes,
            geom_uploads_since_style: mesh.geometry_uploads_since_style,
            ..Default::default()
        };

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("d3d-scene-encoder"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("d3d-scene-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.color_view,
                    depth_slice: None,
                    resolve_target: target.resolve_view.as_ref(),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if use_preview && opts.draw_fill && opts.scalar.domain != ScalarLocation::Edge {
                pass.set_pipeline(&pipes.preview);
                pass.set_bind_group(0, &self.fill_cam_bg, &[]);
                pass.set_bind_group(1, &mesh.preview_tile_bg, &[]);
                pass.set_bind_group(2, &mesh.preview_bg, &[]);
                pass.set_vertex_buffer(0, self.preview_quad_vb.slice(..));
                pass.draw(0..6, 0..1);
            } else if opts.draw_fill && opts.scalar.domain != ScalarLocation::Edge {
                if opts.scalar.active && opts.scalar.domain == ScalarLocation::Face {
                    pass.set_pipeline(&pipes.fill_scalar);
                    pass.set_bind_group(0, &self.fill_cam_bg, &[]);
                    pass.set_bind_group(2, &self.scalar_bg, &[]);
                    for &ti in &self.visible_scratch {
                        if let Some(tile) = &mesh.tiles[ti]
                            && let (Some((fpos, vcount)), Some(fscalar)) =
                                (&tile.face_corner_vb, &tile.face_scalar_vb)
                        {
                            pass.set_bind_group(1, &tile.bind_group, &[]);
                            pass.set_vertex_buffer(0, fpos.slice(..));
                            pass.set_vertex_buffer(1, fscalar.slice(..));
                            pass.draw(0..*vcount, 0..1);
                            stats.triangles_submitted += (*vcount / 3) as u64;
                        }
                    }
                } else if opts.scalar.active && opts.scalar.domain == ScalarLocation::Node {
                    pass.set_pipeline(&pipes.fill_scalar);
                    pass.set_bind_group(0, &self.fill_cam_bg, &[]);
                    pass.set_bind_group(2, &self.scalar_bg, &[]);
                    for &ti in &self.visible_scratch {
                        if let Some(tile) = &mesh.tiles[ti]
                            && let Some((ref ib, count)) = tile.tri_ib
                        {
                            pass.set_bind_group(1, &tile.bind_group, &[]);
                            pass.set_vertex_buffer(0, tile.vb.slice(..));
                            pass.set_vertex_buffer(1, tile.node_scalar_vb.slice(..));
                            pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                            pass.draw_indexed(0..count, 0, 0..1);
                            stats.triangles_submitted += (count / 3) as u64;
                        }
                    }
                } else {
                    pass.set_pipeline(&pipes.fill_flat);
                    pass.set_bind_group(0, &self.fill_cam_bg, &[]);
                    for &ti in &self.visible_scratch {
                        if let Some(tile) = &mesh.tiles[ti]
                            && let Some((ref ib, count)) = tile.tri_ib
                        {
                            pass.set_bind_group(1, &tile.bind_group, &[]);
                            pass.set_vertex_buffer(0, tile.vb.slice(..));
                            pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                            pass.draw_indexed(0..count, 0, 0..1);
                            stats.triangles_submitted += (count / 3) as u64;
                        }
                    }
                }
            }

            let edge_scalar_mode = opts.scalar.active && opts.scalar.domain == ScalarLocation::Edge;
            if opts.draw_edges || edge_scalar_mode {
                let mut any_eligible = false;
                if edge_scalar_mode {
                    pass.set_pipeline(&pipes.edges_scalar);
                    pass.set_bind_group(0, &self.edge_cam_bg, &[]);
                    pass.set_bind_group(2, &self.scalar_bg, &[]);
                } else {
                    pass.set_pipeline(&pipes.edges_flat);
                    pass.set_bind_group(0, &self.edge_cam_bg, &[]);
                }
                for &ti in &self.visible_scratch {
                    if let Some(tile) = &mesh.tiles[ti] {
                        let visible_by_lod = opts.force_edges
                            || tile.edge_len_p90_m * ppm >= quality.edge_px_threshold;
                        if !visible_by_lod {
                            continue;
                        }
                        any_eligible = true;
                        if edge_scalar_mode {
                            if let (Some((epos, vcount)), Some(escalar)) =
                                (&tile.edge_pos_vb, &tile.edge_scalar_vb)
                            {
                                pass.set_bind_group(1, &tile.bind_group, &[]);
                                pass.set_vertex_buffer(0, epos.slice(..));
                                pass.set_vertex_buffer(1, escalar.slice(..));
                                pass.draw(0..*vcount, 0..1);
                                stats.lines_submitted += (*vcount / 2) as u64;
                                stats.drew_edges = true;
                            }
                        } else if let Some((ref ib, count)) = tile.edge_ib {
                            pass.set_bind_group(1, &tile.bind_group, &[]);
                            pass.set_vertex_buffer(0, tile.vb.slice(..));
                            pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                            pass.draw_indexed(0..count, 0, 0..1);
                            stats.lines_submitted += (count / 2) as u64;
                            stats.drew_edges = true;
                        }
                    }
                }
                if !any_eligible && !self.visible_scratch.is_empty() {
                    stats.edges_lod_hidden = true;
                }
            }

            if opts.draw_nodes {
                pass.set_pipeline(&pipes.nodes_flat);
                pass.set_bind_group(0, &self.node_cam_bg, &[]);
                for &ti in &self.visible_scratch {
                    if let Some(tile) = &mesh.tiles[ti]
                        && (opts.force_nodes
                            || tile.node_spacing_median_m * ppm >= quality.node_px_threshold)
                    {
                        pass.set_bind_group(1, &tile.bind_group, &[]);
                        pass.set_vertex_buffer(0, tile.vb.slice(..));
                        pass.draw(0..tile.vertex_count, 0..1);
                        stats.drew_nodes = true;
                    }
                }
            }

            self.draw_overlays(
                device,
                queue,
                &mut pass,
                pipes,
                camera,
                mesh.is_geographic,
                overlays,
                &opts.scalar,
                target.width,
                target.height,
            );
        }

        (encoder, stats)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_overlays(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'_>,
        pipes: &SamplePipelines,
        camera: &Camera2D,
        is_geographic: bool,
        overlays: &OverlayConfig,
        style: &ScalarStyle,
        width: u32,
        height: u32,
    ) {
        let w = width.max(1) as f32;
        let h = height.max(1) as f32;
        let to_ndc = |x: f32, y: f32| -> [f32; 2] { [x / w * 2.0 - 1.0, 1.0 - y / h * 2.0] };
        let scale = (h / 800.0).clamp(0.75, 2.5);
        let fg_u8 = if self.dark_theme {
            [230, 236, 242]
        } else {
            [22, 30, 39]
        };
        let fg_f = if self.dark_theme {
            [0.90, 0.93, 0.95, 0.88]
        } else {
            [0.09, 0.12, 0.15, 0.88]
        };
        let bg_card = if self.dark_theme {
            [0.09, 0.11, 0.14, 0.82]
        } else {
            [0.97, 0.98, 0.99, 0.88]
        };
        let mut line_verts: Vec<ScreenVert> = Vec::new();
        let mut tri_verts: Vec<ScreenVert> = Vec::new();
        let mut text_items: Vec<(String, f32, f32, f32, [u8; 3])> = Vec::new();

        // Graticule lines for geographic CRS.
        if overlays.graticule && is_geographic {
            let b = camera.visible_bounds(w as f64, h as f64);
            let ll0 = inverse_web_mercator(b.min_x, b.min_y);
            let ll1 = inverse_web_mercator(b.max_x, b.max_y);
            let span = (ll1[0] - ll0[0]).abs().max((ll1[1] - ll0[1]).abs());
            let step = nice_step_deg(span / 5.0);
            let gcol = if self.dark_theme {
                [1.0, 1.0, 1.0, 0.14]
            } else {
                [0.0, 0.0, 0.0, 0.12]
            };
            let mut lon = (ll0[0] / step).floor() * step;
            while lon <= ll1[0] {
                let wx = d3d_core::geo::web_mercator_xy(lon, 0.0)[0];
                let sx = camera.world_to_screen([wx, b.min_y], w as f64, h as f64)[0] as f32;
                if sx >= 0.0 && sx <= w {
                    line_verts.push(ScreenVert {
                        pos: to_ndc(sx, 0.0),
                        color: gcol,
                    });
                    line_verts.push(ScreenVert {
                        pos: to_ndc(sx, h),
                        color: gcol,
                    });
                }
                lon += step;
            }
            let mut lat = (ll0[1] / step).floor() * step;
            while lat <= ll1[1] {
                let wy = d3d_core::geo::web_mercator_xy(0.0, lat)[1];
                let sy = camera.world_to_screen([b.min_x, wy], w as f64, h as f64)[1] as f32;
                if sy >= 0.0 && sy <= h {
                    line_verts.push(ScreenVert {
                        pos: to_ndc(0.0, sy),
                        color: gcol,
                    });
                    line_verts.push(ScreenVert {
                        pos: to_ndc(w, sy),
                        color: gcol,
                    });
                }
                lat += step;
            }
        }

        // Scale bar (bottom-left).
        if overlays.scale_bar && camera.pixels_per_meter > 0.0 {
            let target_px = 120.0 * scale;
            let raw_m = target_px as f64 / camera.pixels_per_meter;
            let bar_m = nice_metric_length(raw_m);
            let bar_px = (bar_m * camera.pixels_per_meter) as f32;
            let x0 = 20.0 * scale;
            let y0 = h - 22.0 * scale;
            let tick = 5.0 * scale;
            line_verts.extend_from_slice(&[
                ScreenVert {
                    pos: to_ndc(x0, y0),
                    color: fg_f,
                },
                ScreenVert {
                    pos: to_ndc(x0 + bar_px, y0),
                    color: fg_f,
                },
                ScreenVert {
                    pos: to_ndc(x0, y0 - tick),
                    color: fg_f,
                },
                ScreenVert {
                    pos: to_ndc(x0, y0 + tick * 0.4),
                    color: fg_f,
                },
                ScreenVert {
                    pos: to_ndc(x0 + bar_px, y0 - tick),
                    color: fg_f,
                },
                ScreenVert {
                    pos: to_ndc(x0 + bar_px, y0 + tick * 0.4),
                    color: fg_f,
                },
            ]);
            let lbl = if bar_m >= 1000.0 {
                format!("{:.0} km", bar_m / 1000.0)
            } else {
                format!("{bar_m:.0} m")
            };
            text_items.push((lbl, x0, y0 - 20.0 * scale, 12.0 * scale, fg_u8));
        }

        // LUT colorbar with 5–7 nice rounded ticks following active stretch + NaN swatch.
        if overlays.colorbar {
            let bh = 180.0 * scale;
            let bw = 16.0 * scale;
            let card_w = 96.0 * scale;
            let card_h = bh
                + if overlays.nan_swatch && style.show_nan_swatch {
                    68.0
                } else {
                    44.0
                } * scale;
            let cx = w - card_w - 14.0 * scale;
            let cy = (h - card_h) * 0.5;
            // Backdrop card
            push_rect(&mut tri_verts, cx, cy, card_w, card_h, bg_card, to_ndc);
            let bx = cx + 12.0 * scale;
            let by = cy + 28.0 * scale;
            let segs = 32usize;
            for s in 0..segs {
                let u0 = s as f32 / segs as f32;
                let u1 = (s + 1) as f32 / segs as f32;
                // Bottom = 0 (min), Top = 1 (max)
                let c0 = sample_lut(style.colormap, u0, style.reverse);
                let c1 = sample_lut(style.colormap, u1, style.reverse);
                let cf0 = [
                    c0[0] as f32 / 255.0,
                    c0[1] as f32 / 255.0,
                    c0[2] as f32 / 255.0,
                    1.0,
                ];
                let cf1 = [
                    c1[0] as f32 / 255.0,
                    c1[1] as f32 / 255.0,
                    c1[2] as f32 / 255.0,
                    1.0,
                ];
                let y_bot = by + bh * (1.0 - u0);
                let y_top = by + bh * (1.0 - u1);
                tri_verts.extend_from_slice(&[
                    ScreenVert {
                        pos: to_ndc(bx, y_top),
                        color: cf1,
                    },
                    ScreenVert {
                        pos: to_ndc(bx + bw, y_top),
                        color: cf1,
                    },
                    ScreenVert {
                        pos: to_ndc(bx + bw, y_bot),
                        color: cf0,
                    },
                    ScreenVert {
                        pos: to_ndc(bx, y_top),
                        color: cf1,
                    },
                    ScreenVert {
                        pos: to_ndc(bx + bw, y_bot),
                        color: cf0,
                    },
                    ScreenVert {
                        pos: to_ndc(bx, y_bot),
                        color: cf0,
                    },
                ]);
            }
            // Bar outline
            line_verts.extend_from_slice(&[
                ScreenVert {
                    pos: to_ndc(bx, by),
                    color: fg_f,
                },
                ScreenVert {
                    pos: to_ndc(bx + bw, by),
                    color: fg_f,
                },
                ScreenVert {
                    pos: to_ndc(bx + bw, by),
                    color: fg_f,
                },
                ScreenVert {
                    pos: to_ndc(bx + bw, by + bh),
                    color: fg_f,
                },
                ScreenVert {
                    pos: to_ndc(bx + bw, by + bh),
                    color: fg_f,
                },
                ScreenVert {
                    pos: to_ndc(bx, by + bh),
                    color: fg_f,
                },
                ScreenVert {
                    pos: to_ndc(bx, by + bh),
                    color: fg_f,
                },
                ScreenVert {
                    pos: to_ndc(bx, by),
                    color: fg_f,
                },
            ]);
            let title_lbl = if style.units.is_empty() {
                style.name.clone()
            } else {
                format!("{} ({})", style.name, style.units)
            };
            text_items.push((title_lbl, bx, cy + 7.0 * scale, 11.5 * scale, fg_u8));
            for (val, u) in colorbar_ticks(style.range_min, style.range_max, style.stretch, 5) {
                let ty = by + bh * (1.0 - u);
                line_verts.push(ScreenVert {
                    pos: to_ndc(bx + bw, ty),
                    color: fg_f,
                });
                line_verts.push(ScreenVert {
                    pos: to_ndc(bx + bw + 4.0 * scale, ty),
                    color: fg_f,
                });
                text_items.push((
                    format_tick(val),
                    bx + bw + 7.0 * scale,
                    ty - 7.5 * scale,
                    10.5 * scale,
                    fg_u8,
                ));
            }
            if overlays.nan_swatch && style.show_nan_swatch {
                let ny = by + bh + 12.0 * scale;
                let ns = 11.0 * scale;
                push_rect(
                    &mut tri_verts,
                    bx,
                    ny,
                    ns,
                    ns,
                    [
                        style.nan_color[0],
                        style.nan_color[1],
                        style.nan_color[2],
                        1.0,
                    ],
                    to_ndc,
                );
                text_items.push((
                    "NaN".into(),
                    bx + ns + 6.0 * scale,
                    ny - 2.0 * scale,
                    10.5 * scale,
                    fg_u8,
                ));
            }
        }

        if let Some(title) = &overlays.title
            && !title.is_empty()
        {
            text_items.push((
                title.clone(),
                18.0 * scale,
                14.0 * scale,
                18.0 * scale,
                fg_u8,
            ));
        }
        if let Some(ts) = &overlays.timestamp
            && !ts.is_empty()
        {
            text_items.push((
                ts.clone(),
                18.0 * scale,
                h - 46.0 * scale,
                13.0 * scale,
                fg_u8,
            ));
        }

        if !tri_verts.is_empty() {
            let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("d3d-overlay-tri-vb"),
                contents: bytemuck::cast_slice(&tri_verts),
                usage: wgpu::BufferUsages::VERTEX,
            });
            pass.set_pipeline(&pipes.overlay_tris);
            pass.set_vertex_buffer(0, vb.slice(..));
            pass.draw(0..tri_verts.len() as u32, 0..1);
        }
        if !line_verts.is_empty() {
            let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("d3d-overlay-line-vb"),
                contents: bytemuck::cast_slice(&line_verts),
                usage: wgpu::BufferUsages::VERTEX,
            });
            pass.set_pipeline(&pipes.overlay_lines);
            pass.set_vertex_buffer(0, vb.slice(..));
            pass.draw(0..line_verts.len() as u32, 0..1);
        }
        for (txt, tx, ty, px, col) in text_items {
            pipes
                .text
                .draw_text(device, queue, pass, &txt, tx, ty, px, col, width, height);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_to_target(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &OffscreenTarget,
        clear: wgpu::Color,
        mesh: &MeshGpuResource,
        camera: &Camera2D,
        opts: &LayerDrawOptions,
        quality: QualityDecision,
        overlays: &OverlayConfig,
    ) -> FrameStats {
        let (encoder, stats) = self.encode_mesh(
            device, queue, target, clear, mesh, camera, opts, quality, overlays,
        );
        queue.submit(Some(encoder.finish()));
        stats
    }

    /// Canonical export contract shared by headless tests, `d3d-cli render`, `Ctrl+Shift+S`
    /// screenshots, and Phase 2 animation export. Reuses `target` and `readback`.
    #[allow(clippy::too_many_arguments)]
    pub fn render_frame_to_buffer(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mesh: &MeshGpuResource,
        camera: &Camera2D,
        opts: &LayerDrawOptions,
        quality: QualityDecision,
        overlays: &OverlayConfig,
        out_size: (u32, u32),
        clear: wgpu::Color,
        target: &mut OffscreenTarget,
        readback: &mut ReadbackRing,
    ) -> Result<(Vec<u8>, FrameStats), RenderError> {
        let (w, h) = (out_size.0.max(1), out_size.1.max(1));
        if !target.matches(w, h, quality.sample_count) {
            *target = OffscreenTarget::new(device, w, h, quality.sample_count);
        }
        let (mut encoder, stats) = self.encode_mesh(
            device, queue, target, clear, mesh, camera, opts, quality, overlays,
        );
        let (buf, padded) = readback.ensure(device, w, h);
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: target.final_texture(),
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));
        let rgba = readback_rgba(device, buf, w, h, padded)?;
        Ok((rgba, stats))
    }

    /// Flat/default convenience wrapper returning RGBA8 image bytes (`out_size.0 × out_size.1`).
    #[allow(clippy::too_many_arguments)]
    pub fn render_to_image(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mesh: &MeshGpuResource,
        camera: &Camera2D,
        opts: &LayerDrawOptions,
        quality: QualityDecision,
        overlays: &OverlayConfig,
        out_size: (u32, u32),
        clear: wgpu::Color,
    ) -> Result<(Vec<u8>, FrameStats), RenderError> {
        let mut target = OffscreenTarget::new(
            device,
            out_size.0.max(1),
            out_size.1.max(1),
            quality.sample_count,
        );
        let mut readback = ReadbackRing::new();
        self.render_frame_to_buffer(
            device,
            queue,
            mesh,
            camera,
            opts,
            quality,
            overlays,
            out_size,
            clear,
            &mut target,
            &mut readback,
        )
    }

    /// Styled scalar convenience wrapper for `d3d-cli render` (`--colormap`, `--range`,
    /// `--auto-percentile`, `--stretch`, `--reverse`). Returns `(rgba, stats, resolved_style)`.
    #[allow(clippy::too_many_arguments)]
    pub fn render_to_image_with_style(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mesh: &mut MeshGpuResource,
        camera: &Camera2D,
        scalar_opts: &ScalarRenderOptions,
        quality: QualityDecision,
        overlays: &OverlayConfig,
        out_size: (u32, u32),
        clear: wgpu::Color,
    ) -> Result<(Vec<u8>, FrameStats, ScalarStyle), RenderError> {
        let style = scalar_opts.resolve_style();
        mesh.write_scalar_slice(queue, style.domain, &scalar_opts.values);
        if style.domain == ScalarLocation::Node {
            mesh.recolor_preview(queue, &style);
        }
        let draw_opts = LayerDrawOptions {
            draw_fill: style.domain != ScalarLocation::Edge,
            draw_edges: scalar_opts.draw_edges || style.domain == ScalarLocation::Edge,
            force_edges: scalar_opts.force_edges,
            use_preview: style.domain == ScalarLocation::Node,
            scalar: style.clone(),
            ..Default::default()
        };
        let (rgba, stats) = self.render_to_image(
            device, queue, mesh, camera, &draw_opts, quality, overlays, out_size, clear,
        )?;
        Ok((rgba, stats, style))
    }
}

fn push_rect(
    out: &mut Vec<ScreenVert>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: [f32; 4],
    to_ndc: impl Fn(f32, f32) -> [f32; 2],
) {
    out.extend_from_slice(&[
        ScreenVert {
            pos: to_ndc(x, y),
            color,
        },
        ScreenVert {
            pos: to_ndc(x + w, y),
            color,
        },
        ScreenVert {
            pos: to_ndc(x + w, y + h),
            color,
        },
        ScreenVert {
            pos: to_ndc(x, y),
            color,
        },
        ScreenVert {
            pos: to_ndc(x + w, y + h),
            color,
        },
        ScreenVert {
            pos: to_ndc(x, y + h),
            color,
        },
    ]);
}

fn nice_metric_length(raw: f64) -> f64 {
    if raw <= 0.0 || !raw.is_finite() {
        return 100.0;
    }
    let exp = 10.0_f64.powf(raw.log10().floor());
    let f = raw / exp;
    let nice = if f < 1.5 {
        1.0
    } else if f < 3.5 {
        2.0
    } else if f < 7.5 {
        5.0
    } else {
        10.0
    };
    nice * exp
}

fn nice_step_deg(raw: f64) -> f64 {
    for s in [
        0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0,
    ] {
        if raw <= s {
            return s;
        }
    }
    45.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::{AdapterOptions, GpuContext};
    use crate::quality::QualityGovernor;
    use crate::target::write_png;
    use crate::tiles::build_tiles;
    use d3d_core::{Bbox, Crs, Mesh, MeshMetadata, Quality};
    use std::collections::BTreeMap;

    fn tiny_quad_mesh() -> Mesh {
        Mesh {
            node_xy: vec![
                [0.0, 0.0],
                [100.0, 0.0],
                [200.0, 0.0],
                [0.0, 100.0],
                [100.0, 100.0],
                [200.0, 100.0],
            ],
            node_z: Some(vec![-20.0, -5.0, f64::NAN, -15.0, -2.0, 5.0]),
            node_z_missing: 1,
            face_offsets: vec![0, 4, 8],
            face_nodes: vec![0, 1, 4, 3, 1, 2, 5, 4],
            edges: vec![[0, 1], [1, 2], [3, 4], [4, 5], [0, 3], [1, 4], [2, 5]],
            bbox: Bbox {
                min_x: 0.0,
                max_x: 200.0,
                min_y: 0.0,
                max_y: 100.0,
            },
            crs: Crs::Projected {
                epsg: None,
                units: "m".into(),
            },
            metadata: MeshMetadata {
                source: None,
                title: None,
                conventions: None,
                history: None,
                container: "synthetic".into(),
                mesh_variable: "mesh2d".into(),
                global_attributes: BTreeMap::new(),
            },
            time_axis: None,
        }
    }

    #[test]
    fn nan_face_renders_nan_color_not_colormap_minimum() {
        let opts = AdapterOptions {
            backend: Some("cpu".into()),
            ..Default::default()
        };
        let Ok(ctx) = GpuContext::new(&opts) else {
            eprintln!("skipping NaN face test: no CPU adapter");
            return;
        };
        let mesh = tiny_quad_mesh();
        let cpu = build_tiles(&mesh, 256);
        let mut renderer = SceneRenderer::new(&ctx.device);
        let mut gpu = renderer.create_mesh_resource(&ctx.device, &ctx.queue, cpu);
        gpu.upload_all(&renderer, &ctx.device, &ctx.queue);
        let cam = Camera2D::fit_bounds(gpu.bounds, 512.0, 320.0, 0.12);
        let quality = QualityGovernor::default().decide(Quality::Balanced);
        let overlays = OverlayConfig::default();
        // Face 0 is all-NaN (dry cell), face 1 is finite.
        let scalar_opts = ScalarRenderOptions {
            domain: ScalarLocation::Face,
            name: "s1".into(),
            units: "m".into(),
            values: vec![f32::NAN, 5.0],
            colormap: Colormap::Viridis,
            reverse: false,
            stretch: Stretch::Linear,
            range_min: Some(0.0),
            range_max: Some(10.0),
            auto_percentile: None,
            clip: true,
            show_nan_swatch: true,
            nan_color: [0.33, 0.37, 0.41],
            opacity: 1.0,
            draw_edges: false,
            force_edges: false,
        };
        let clear = wgpu::Color {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        };
        let (rgba, _stats, _style) = renderer
            .render_to_image_with_style(
                &ctx.device,
                &ctx.queue,
                &mut gpu,
                &cam,
                &scalar_opts,
                quality,
                &overlays,
                (512, 320),
                clear,
            )
            .expect("render");
        let sample = |world: [f64; 2]| -> [u8; 3] {
            let [sx, sy] = cam.world_to_screen(world, 512.0, 320.0);
            let x = (sx.round() as usize).clamp(0, 511);
            let y = (sy.round() as usize).clamp(0, 319);
            let i = (y * 512 + x) * 4;
            [rgba[i], rgba[i + 1], rgba[i + 2]]
        };
        let nan_px = sample([50.0, 50.0]);
        let wet_px = sample([150.0, 50.0]);
        // NaN color [0.33, 0.37, 0.41] -> ~(84,94,105), not viridis minimum (68,1,84).
        assert!(
            (nan_px[0] as i32 - 84).abs() <= 4
                && (nan_px[1] as i32 - 94).abs() <= 4
                && (nan_px[2] as i32 - 105).abs() <= 4,
            "NaN face pixel {nan_px:?} should be the gray NaN swatch color"
        );
        assert_ne!(wet_px, nan_px, "wet face should use the colormap, not NaN");
    }

    #[test]
    fn headless_scalar_domains_render_deterministically_with_zero_geom_uploads() {
        let opts = AdapterOptions {
            backend: Some("cpu".into()),
            ..Default::default()
        };
        let Ok(ctx) = GpuContext::new(&opts) else {
            eprintln!("skipping headless scalar test: no CPU adapter");
            return;
        };
        let mesh = tiny_quad_mesh();
        let cpu = build_tiles(&mesh, 256);
        let mut renderer = SceneRenderer::new(&ctx.device);
        let mut gpu = renderer.create_mesh_resource(&ctx.device, &ctx.queue, cpu);
        gpu.upload_all(&renderer, &ctx.device, &ctx.queue);
        gpu.reset_geom_upload_counter();

        let cam = Camera2D::fit_bounds(gpu.bounds, 512.0, 320.0, 0.12);
        let quality = QualityGovernor::default().decide(Quality::Balanced);
        let overlays = OverlayConfig {
            colorbar: true,
            scale_bar: true,
            graticule: false,
            title: Some("M3 Scalar Test".into()),
            timestamp: None,
            nan_swatch: true,
        };
        let clear = wgpu::Color {
            r: 0.06,
            g: 0.08,
            b: 0.11,
            a: 1.0,
        };

        // 1. Node domain (bathymetry with NaN node).
        let node_opts = ScalarRenderOptions {
            domain: ScalarLocation::Node,
            name: "z".into(),
            units: "m".into(),
            values: vec![-20.0, -5.0, f32::NAN, -15.0, -2.0, 5.0],
            colormap: Colormap::Bathymetry,
            reverse: false,
            stretch: Stretch::Symlog,
            range_min: None,
            range_max: None,
            auto_percentile: Some((2.0, 98.0)),
            clip: true,
            show_nan_swatch: true,
            nan_color: [0.33, 0.37, 0.41],
            opacity: 1.0,
            draw_edges: true,
            force_edges: true,
        };
        let (r1, s1, _) = renderer
            .render_to_image_with_style(
                &ctx.device,
                &ctx.queue,
                &mut gpu,
                &cam,
                &node_opts,
                quality,
                &overlays,
                (512, 320),
                clear,
            )
            .expect("node scalar render 1");
        let (r2, _, _) = renderer
            .render_to_image_with_style(
                &ctx.device,
                &ctx.queue,
                &mut gpu,
                &cam,
                &node_opts,
                quality,
                &overlays,
                (512, 320),
                clear,
            )
            .expect("node scalar render 2");
        assert_eq!(
            write_png(512, 320, &r1).unwrap(),
            write_png(512, 320, &r2).unwrap()
        );
        assert_eq!(
            s1.geom_uploads_since_style, 0,
            "style/scalar updates must not upload geometry"
        );
        assert!(s1.triangles_submitted >= 4);

        // 2. Face domain (derived face area).
        let face_opts = ScalarRenderOptions {
            domain: ScalarLocation::Face,
            name: "area".into(),
            units: "m2".into(),
            values: vec![10_000.0, 20_000.0],
            colormap: Colormap::Viridis,
            ..node_opts.clone()
        };
        let (_rf, sf, _) = renderer
            .render_to_image_with_style(
                &ctx.device,
                &ctx.queue,
                &mut gpu,
                &cam,
                &face_opts,
                quality,
                &overlays,
                (512, 320),
                clear,
            )
            .expect("face scalar render");
        assert_eq!(sf.geom_uploads_since_style, 0);
        assert!(sf.triangles_submitted >= 4);

        // 3. Edge domain (derived edge length).
        let edge_opts = ScalarRenderOptions {
            domain: ScalarLocation::Edge,
            name: "edge_length".into(),
            units: "m".into(),
            values: vec![100.0, 120.0, 140.0, 160.0, 180.0, 200.0, 220.0],
            colormap: Colormap::Turbo,
            ..node_opts
        };
        let (_re, se, _) = renderer
            .render_to_image_with_style(
                &ctx.device,
                &ctx.queue,
                &mut gpu,
                &cam,
                &edge_opts,
                quality,
                &overlays,
                (512, 320),
                clear,
            )
            .expect("edge scalar render");
        assert_eq!(se.geom_uploads_since_style, 0);
        assert!(se.lines_submitted >= 7);
    }
}
