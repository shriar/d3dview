//! Occupancy-driven sparse spatial tiling, BVH frustum culling, per-tile edge/node LOD
//! stats, and premultiplied-alpha mipmapped overview preview raster.

use std::collections::HashMap;
use std::time::Instant;

use d3d_core::Mesh;
use d3d_core::geo::web_mercator_xy;
use rayon::prelude::*;

/// Minimal open-addressing `u32 -> u32` hash map with Fibonacci multiplicative hashing.
/// Avoids SipHash overhead during per-tile vertex interning while staying single-threaded
/// inside each tile worker (100% deterministic local vertex indices).
struct FastU32Map {
    keys: Vec<u32>,
    vals: Vec<u32>,
    mask: usize,
    len: usize,
}

impl FastU32Map {
    fn with_capacity(expected: usize) -> Self {
        let cap = (expected * 2).max(16).next_power_of_two();
        Self {
            keys: vec![u32::MAX; cap],
            vals: vec![0; cap],
            mask: cap - 1,
            len: 0,
        }
    }

    #[inline]
    fn hash(k: u32) -> usize {
        k.wrapping_mul(0x9E37_79B1) as usize
    }

    #[inline]
    fn get(&self, k: u32) -> Option<u32> {
        let mut idx = Self::hash(k) & self.mask;
        loop {
            let cur = self.keys[idx];
            if cur == k {
                return Some(self.vals[idx]);
            }
            if cur == u32::MAX {
                return None;
            }
            idx = (idx + 1) & self.mask;
        }
    }

    #[inline]
    fn insert(&mut self, k: u32, v: u32) {
        if (self.len + 1) * 4 >= self.keys.len() * 3 {
            self.grow();
        }
        let mut idx = Self::hash(k) & self.mask;
        loop {
            let cur = self.keys[idx];
            if cur == u32::MAX || cur == k {
                if cur == u32::MAX {
                    self.len += 1;
                }
                self.keys[idx] = k;
                self.vals[idx] = v;
                return;
            }
            idx = (idx + 1) & self.mask;
        }
    }

    fn grow(&mut self) {
        let new_cap = self.keys.len() * 2;
        let old_keys = std::mem::replace(&mut self.keys, vec![u32::MAX; new_cap]);
        let old_vals = std::mem::replace(&mut self.vals, vec![0; new_cap]);
        self.mask = new_cap - 1;
        self.len = 0;
        for (k, v) in old_keys.into_iter().zip(old_vals) {
            if k != u32::MAX {
                self.insert(k, v);
            }
        }
    }
}

pub const DEFAULT_TARGET_FACES: usize = 12_000;
pub const PREVIEW_MAX_DIM: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TileAabb {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl TileAabb {
    pub fn empty() -> Self {
        Self {
            min_x: f64::INFINITY,
            min_y: f64::INFINITY,
            max_x: f64::NEG_INFINITY,
            max_y: f64::NEG_INFINITY,
        }
    }

    pub fn is_valid(&self) -> bool {
        self.min_x <= self.max_x && self.min_y <= self.max_y
    }

    pub fn include(&mut self, x: f64, y: f64) {
        self.min_x = self.min_x.min(x);
        self.min_y = self.min_y.min(y);
        self.max_x = self.max_x.max(x);
        self.max_y = self.max_y.max(y);
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            min_x: self.min_x.min(other.min_x),
            min_y: self.min_y.min(other.min_y),
            max_x: self.max_x.max(other.max_x),
            max_y: self.max_y.max(other.max_y),
        }
    }

    pub fn intersects(&self, other: &Self) -> bool {
        self.max_x >= other.min_x
            && self.min_x <= other.max_x
            && self.max_y >= other.min_y
            && self.min_y <= other.max_y
    }

    pub fn center(&self) -> [f64; 2] {
        [
            (self.min_x + self.max_x) * 0.5,
            (self.min_y + self.max_y) * 0.5,
        ]
    }

    pub fn width(&self) -> f64 {
        (self.max_x - self.min_x).max(0.0)
    }

    pub fn height(&self) -> f64 {
        (self.max_y - self.min_y).max(0.0)
    }
}

/// Ready-to-upload CPU data for one sparse spatial tile.
#[derive(Debug, Clone)]
pub struct TileData {
    pub origin: [f64; 2],
    pub bounds: TileAabb,
    /// Tile-local f32 vertex positions relative to `origin` (no large-coord precision loss).
    pub positions: Vec<[f32; 2]>,
    pub tri_indices: Vec<u32>,
    pub edge_indices: Vec<u32>,
    /// Global node id for each vertex in `positions` (used by node `write_scalar_slice`).
    pub local_to_node: Vec<u32>,
    /// Non-indexed face-corner positions (`3 * tri_count`) for exact per-face scalar coloring.
    pub face_corner_positions: Vec<[f32; 2]>,
    /// Global face id for each triangle (`face_corner_positions.len() / 3`).
    pub tri_face_ids: Vec<u32>,
    /// Non-indexed edge vertex positions (`2 * edge_count`) for exact per-edge scalar coloring.
    pub edge_vertex_positions: Vec<[f32; 2]>,
    /// Global edge id for each line segment (`edge_vertex_positions.len() / 2`).
    pub edge_ids: Vec<u32>,
    pub face_count: usize,
    pub edge_count: usize,
    pub edge_len_median_m: f64,
    pub edge_len_p90_m: f64,
    pub node_spacing_median_m: f64,
}

#[derive(Debug, Clone)]
enum BvhChild {
    Leaf(usize),
    Internal(usize, usize),
}

#[derive(Debug, Clone)]
pub struct BvhNode {
    pub bounds: TileAabb,
    child: BvhChild,
}

/// Flat AABB BVH over sparse tiles for fast, allocation-free per-frame frustum culling.
#[derive(Debug, Clone, Default)]
pub struct TileBvh {
    nodes: Vec<BvhNode>,
    root: Option<usize>,
}

impl TileBvh {
    pub fn build(bounds: &[TileAabb]) -> Self {
        if bounds.is_empty() {
            return Self::default();
        }
        let mut indices: Vec<usize> = (0..bounds.len()).collect();
        let mut nodes = Vec::with_capacity(bounds.len() * 2);
        let root = build_bvh_recursive(bounds, &mut indices, &mut nodes);
        Self {
            nodes,
            root: Some(root),
        }
    }

    pub fn query_visible(&self, view: &TileAabb, out: &mut Vec<usize>) {
        out.clear();
        let Some(root) = self.root else {
            return;
        };
        let mut stack = [0usize; 64];
        let mut sp = 1usize;
        stack[0] = root;
        while sp > 0 {
            sp -= 1;
            let n = &self.nodes[stack[sp]];
            if !n.bounds.intersects(view) {
                continue;
            }
            match n.child {
                BvhChild::Leaf(tile_idx) => out.push(tile_idx),
                BvhChild::Internal(a, b) => {
                    if sp + 2 <= stack.len() {
                        stack[sp] = a;
                        stack[sp + 1] = b;
                        sp += 2;
                    }
                }
            }
        }
    }
}

fn build_bvh_recursive(
    bounds: &[TileAabb],
    indices: &mut [usize],
    nodes: &mut Vec<BvhNode>,
) -> usize {
    let mut total = TileAabb::empty();
    for &i in indices.iter() {
        total = total.union(bounds[i]);
    }
    if indices.len() == 1 {
        let idx = nodes.len();
        nodes.push(BvhNode {
            bounds: total,
            child: BvhChild::Leaf(indices[0]),
        });
        return idx;
    }
    let split_x = total.width() >= total.height();
    indices.sort_by(|&a, &b| {
        let ca = bounds[a].center();
        let cb = bounds[b].center();
        let va = if split_x { ca[0] } else { ca[1] };
        let vb = if split_x { cb[0] } else { cb[1] };
        va.partial_cmp(&vb).unwrap_or(std::cmp::Ordering::Equal)
    });
    let mid = indices.len() / 2;
    let left = build_bvh_recursive(bounds, &mut indices[..mid], nodes);
    let right = build_bvh_recursive(bounds, &mut indices[mid..], nodes);
    let idx = nodes.len();
    nodes.push(BvhNode {
        bounds: total,
        child: BvhChild::Internal(left, right),
    });
    idx
}

/// Premultiplied-alpha mipmapped overview raster built once at load time.
/// Empty pixels are `(0, 0, 0, 0)` so bilinear/mipmap filtering produces no riverbank halos.
#[derive(Debug, Clone)]
pub struct PreviewRaster {
    pub bounds: TileAabb,
    pub width: u32,
    pub height: u32,
    /// Mip levels from level 0 (`width × height`) down to `1×1`, RGBA8 premultiplied.
    pub mips: Vec<(u32, u32, Vec<u8>)>,
    /// Per-pixel mean scalar (`NaN` for empty/uncovered pixels) for LUT recoloring.
    pub mean_scalar: Vec<f32>,
    /// Per-pixel hit count (`0` = transparent background).
    pub coverage: Vec<u32>,
}

/// Complete CPU tiled representation of a mesh ready for progressive GPU upload.
#[derive(Debug, Clone)]
pub struct MeshCpuTiles {
    pub bounds: TileAabb,
    pub tiles: Vec<TileData>,
    pub bvh: TileBvh,
    pub preview: PreviewRaster,
    pub node_count: usize,
    pub face_count: usize,
    pub edge_count: usize,
    pub global_median_edge_m: f64,
    pub is_geographic: bool,
}

fn percentile_sorted(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let pos = (sorted.len() - 1) as f64 * p;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    let w = pos - lo as f64;
    sorted[lo] * (1.0 - w) + sorted[hi.min(sorted.len() - 1)] * w
}

fn subdivide_bucket(
    faces: Vec<usize>,
    centroids: &[[f64; 2]],
    target_faces: usize,
    depth: usize,
    out: &mut Vec<Vec<usize>>,
) {
    if faces.len() <= target_faces || depth >= 10 {
        if !faces.is_empty() {
            out.push(faces);
        }
        return;
    }
    let mut b = TileAabb::empty();
    for &f in &faces {
        b.include(centroids[f][0], centroids[f][1]);
    }
    let c = b.center();
    let split_x = b.width() >= b.height();
    let mut lo = Vec::with_capacity(faces.len() / 2 + 1);
    let mut hi = Vec::with_capacity(faces.len() / 2 + 1);
    for f in faces {
        let v = if split_x {
            centroids[f][0]
        } else {
            centroids[f][1]
        };
        let mid = if split_x { c[0] } else { c[1] };
        if v < mid {
            lo.push(f);
        } else {
            hi.push(f);
        }
    }
    if lo.is_empty() || hi.is_empty() {
        // Coincident centroids: split arbitrarily by index to guarantee termination.
        let mut all = if lo.is_empty() { hi } else { lo };
        let half = all.split_off(all.len() / 2);
        subdivide_bucket(all, centroids, target_faces, depth + 1, out);
        subdivide_bucket(half, centroids, target_faces, depth + 1, out);
    } else {
        subdivide_bucket(lo, centroids, target_faces, depth + 1, out);
        subdivide_bucket(hi, centroids, target_faces, depth + 1, out);
    }
}

/// Builds a premultiplied-alpha overview raster (M2 flat bathymetry tint; M3 colors via LUT).
pub fn build_preview_raster(
    mesh: &Mesh,
    disp_xy: &[[f64; 2]],
    bounds: TileAabb,
    base_rgb: [u8; 3],
) -> PreviewRaster {
    build_preview_raster_impl(mesh, disp_xy, bounds, base_rgb, true)
}

fn build_preview_raster_impl(
    mesh: &Mesh,
    disp_xy: &[[f64; 2]],
    bounds: TileAabb,
    base_rgb: [u8; 3],
    build_flat_mips: bool,
) -> PreviewRaster {
    let bw = bounds.width().max(1.0);
    let bh = bounds.height().max(1.0);
    let aspect = bw / bh;
    let (w, h) = if aspect >= 1.0 {
        (
            PREVIEW_MAX_DIM as u32,
            ((PREVIEW_MAX_DIM as f64 / aspect).round() as u32).clamp(1, PREVIEW_MAX_DIM as u32),
        )
    } else {
        (
            ((PREVIEW_MAX_DIM as f64 * aspect).round() as u32).clamp(1, PREVIEW_MAX_DIM as u32),
            PREVIEW_MAX_DIM as u32,
        )
    };
    let n_px = (w as usize) * (h as usize);
    let sx = (w as f64 - 1.0) / bw;
    let sy = (h as f64 - 1.0) / bh;
    let wu = w as usize;
    let hu = h as usize;
    let n_faces = mesh.face_count();
    let chunk_size = (n_faces / rayon::current_num_threads().max(1)).clamp(4_096, 65_536);
    let (coverage, scalar_sum, scalar_cnt) = if n_faces < 32_768 {
        let mut cov = vec![0u32; n_px];
        let mut sum = vec![0.0f64; n_px];
        let mut cnt = vec![0u32; n_px];
        splat_faces_into(
            mesh, disp_xy, bounds, sx, sy, wu, hu, 0, n_faces, &mut cov, &mut sum, &mut cnt,
        );
        (cov, sum, cnt)
    } else {
        let starts: Vec<usize> = (0..n_faces).step_by(chunk_size).collect();
        starts
            .into_par_iter()
            .fold(
                || (vec![0u32; n_px], vec![0.0f64; n_px], vec![0u32; n_px]),
                |(mut cov, mut sum, mut cnt), start| {
                    let end = (start + chunk_size).min(n_faces);
                    splat_faces_into(
                        mesh, disp_xy, bounds, sx, sy, wu, hu, start, end, &mut cov, &mut sum,
                        &mut cnt,
                    );
                    (cov, sum, cnt)
                },
            )
            .reduce(
                || (vec![0u32; n_px], vec![0.0f64; n_px], vec![0u32; n_px]),
                |(mut c1, mut s1, mut n1), (c2, s2, n2)| {
                    for i in 0..n_px {
                        c1[i] = c1[i].saturating_add(c2[i]);
                        s1[i] += s2[i];
                        n1[i] = n1[i].saturating_add(n2[i]);
                    }
                    (c1, s1, n1)
                },
            )
    };
    let mut mean_scalar = vec![f32::NAN; n_px];
    for i in 0..n_px {
        if scalar_cnt[i] > 0 {
            mean_scalar[i] = (scalar_sum[i] / scalar_cnt[i] as f64) as f32;
        }
    }
    let mips = if build_flat_mips {
        let mut level0 = vec![0u8; n_px * 4];
        for (i, &cov) in coverage.iter().enumerate() {
            if cov > 0 {
                // Premultiplied alpha (full opacity where covered; empty stays 0,0,0,0).
                level0[i * 4] = base_rgb[0];
                level0[i * 4 + 1] = base_rgb[1];
                level0[i * 4 + 2] = base_rgb[2];
                level0[i * 4 + 3] = 255;
            }
        }
        build_premultiplied_mips(w, h, level0)
    } else {
        Vec::new()
    };
    PreviewRaster {
        bounds,
        width: w,
        height: h,
        mips,
        mean_scalar,
        coverage,
    }
}

#[allow(clippy::too_many_arguments)]
fn splat_faces_into(
    mesh: &Mesh,
    disp_xy: &[[f64; 2]],
    bounds: TileAabb,
    sx: f64,
    sy: f64,
    w: usize,
    h: usize,
    start: usize,
    end: usize,
    coverage: &mut [u32],
    scalar_sum: &mut [f64],
    scalar_cnt: &mut [u32],
) {
    let nz_opt = mesh.node_z.as_deref();
    for f in start..end {
        let corners = mesh.face(f);
        if corners.is_empty() {
            continue;
        }
        let mut fmin_x = f64::INFINITY;
        let mut fmax_x = f64::NEG_INFINITY;
        let mut fmin_y = f64::INFINITY;
        let mut fmax_y = f64::NEG_INFINITY;
        let mut fz_sum = 0.0f64;
        let mut fz_cnt = 0u32;
        for &n in corners {
            let p = disp_xy[n as usize];
            fmin_x = fmin_x.min(p[0]);
            fmax_x = fmax_x.max(p[0]);
            fmin_y = fmin_y.min(p[1]);
            fmax_y = fmax_y.max(p[1]);
            if let Some(nz) = nz_opt {
                let z = nz[n as usize];
                if z.is_finite() {
                    fz_sum += z;
                    fz_cnt += 1;
                }
            }
        }
        let fz_mean = if fz_cnt > 0 {
            Some(fz_sum / fz_cnt as f64)
        } else {
            None
        };
        let x0 =
            (((fmin_x - bounds.min_x) * sx).floor() as isize).clamp(0, w as isize - 1) as usize;
        let x1 = (((fmax_x - bounds.min_x) * sx).ceil() as isize).clamp(0, w as isize - 1) as usize;
        let y0 =
            (((bounds.max_y - fmax_y) * sy).floor() as isize).clamp(0, h as isize - 1) as usize;
        let y1 = (((bounds.max_y - fmin_y) * sy).ceil() as isize).clamp(0, h as isize - 1) as usize;
        if (x1 - x0) <= 64 && (y1 - y0) <= 64 {
            for y in y0..=y1 {
                let row = y * w;
                for x in x0..=x1 {
                    let idx = row + x;
                    coverage[idx] = coverage[idx].saturating_add(1);
                    if let Some(z) = fz_mean {
                        scalar_sum[idx] += z;
                        scalar_cnt[idx] = scalar_cnt[idx].saturating_add(1);
                    }
                }
            }
        } else {
            let cx = ((x0 + x1) / 2).min(w - 1);
            let cy = ((y0 + y1) / 2).min(h - 1);
            let idx = cy * w + cx;
            coverage[idx] = coverage[idx].saturating_add(1);
            if let Some(z) = fz_mean {
                scalar_sum[idx] += z;
                scalar_cnt[idx] = scalar_cnt[idx].saturating_add(1);
            }
        }
    }
}

/// Builds box-filtered premultiplied-alpha mip levels down to `1×1`.
pub fn build_premultiplied_mips(w: u32, h: u32, level0: Vec<u8>) -> Vec<(u32, u32, Vec<u8>)> {
    let mut mips = vec![(w, h, level0)];
    loop {
        let (pw, ph, prev) = mips.last().expect("mip 0 exists");
        if *pw == 1 && *ph == 1 {
            break;
        }
        let nw = (*pw / 2).max(1);
        let nh = (*ph / 2).max(1);
        let mut next = vec![0u8; (nw * nh * 4) as usize];
        for y in 0..nh {
            for x in 0..nw {
                let mut sum = [0u32; 4];
                let mut count = 0u32;
                for dy in 0..2 {
                    let sy = (y * 2 + dy).min(*ph - 1);
                    for dx in 0..2 {
                        let sx = (x * 2 + dx).min(*pw - 1);
                        let i = ((sy * *pw + sx) * 4) as usize;
                        sum[0] += prev[i] as u32;
                        sum[1] += prev[i + 1] as u32;
                        sum[2] += prev[i + 2] as u32;
                        sum[3] += prev[i + 3] as u32;
                        count += 1;
                    }
                }
                let o = ((y * nw + x) * 4) as usize;
                next[o] = (sum[0] / count) as u8;
                next[o + 1] = (sum[1] / count) as u8;
                next[o + 2] = (sum[2] / count) as u8;
                next[o + 3] = (sum[3] / count) as u8;
            }
        }
        mips.push((nw, nh, next));
    }
    mips
}

/// Converts a `Mesh` into sparse occupancy tiles (zero empty tiles), per-tile LOD metrics,
/// a flat culling BVH, and a premultiplied-alpha mipmapped overview raster.
/// Parallelized with `rayon` while preserving **100% deterministic** tile order and indices.
pub fn build_tiles(mesh: &Mesh, target_faces: usize) -> MeshCpuTiles {
    build_tiles_with_options(mesh, target_faces, true)
}

/// Same as `build_tiles`, but lets callers skip generating the flat-colored preview mip chain
/// when they immediately follow with `colorize_preview_cpu`.
pub fn build_tiles_with_options(
    mesh: &Mesh,
    target_faces: usize,
    build_flat_mips: bool,
) -> MeshCpuTiles {
    let t_total = Instant::now();
    let target_faces = target_faces.max(256);

    let t0 = Instant::now();
    let disp_xy: Vec<[f64; 2]> = if mesh.crs.is_geographic() {
        mesh.node_xy
            .par_iter()
            .map(|p| web_mercator_xy(p[0], p[1]))
            .collect()
    } else {
        mesh.node_xy.clone()
    };
    let mut bounds = disp_xy
        .par_iter()
        .fold(TileAabb::empty, |mut b, p| {
            b.include(p[0], p[1]);
            b
        })
        .reduce(TileAabb::empty, TileAabb::union);
    if !bounds.is_valid() {
        bounds = TileAabb {
            min_x: 0.0,
            min_y: 0.0,
            max_x: 1.0,
            max_y: 1.0,
        };
    }
    let disp_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let t1 = Instant::now();
    let n_faces = mesh.face_count();
    let centroids: Vec<[f64; 2]> = (0..n_faces)
        .into_par_iter()
        .map(|f| {
            let corners = mesh.face(f);
            let mut sx = 0.0;
            let mut sy = 0.0;
            for &n in corners {
                let p = disp_xy[n as usize];
                sx += p[0];
                sy += p[1];
            }
            let inv = 1.0 / corners.len().max(1) as f64;
            [sx * inv, sy * inv]
        })
        .collect();

    // Spatial hash bucketing (64×64 grid drops empty cells immediately on sparse river meshes).
    const GRID: f64 = 64.0;
    let bw = bounds.width().max(1.0);
    let bh = bounds.height().max(1.0);
    let mut hash: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (f, c) in centroids.iter().enumerate() {
        let gx = (((c[0] - bounds.min_x) / bw) * GRID)
            .floor()
            .clamp(0.0, GRID - 1.0) as u32;
        let gy = (((c[1] - bounds.min_y) / bh) * GRID)
            .floor()
            .clamp(0.0, GRID - 1.0) as u32;
        hash.entry((gx, gy)).or_default().push(f);
    }

    // Sort bucket keys before subdividing so tile generation is strictly deterministic.
    let mut hash_entries: Vec<((u32, u32), Vec<usize>)> = hash.into_iter().collect();
    hash_entries.sort_unstable_by_key(|(k, _)| *k);
    let mut buckets: Vec<Vec<usize>> = Vec::with_capacity(hash_entries.len());
    for (_key, faces) in hash_entries {
        subdivide_bucket(faces, &centroids, target_faces, 0, &mut buckets);
    }

    // Sort buckets by spatial Morton-like key for cache locality.
    buckets.sort_by_key(|b| {
        let c = centroids[b[0]];
        let gx = (((c[0] - bounds.min_x) / bw) * 1024.0).clamp(0.0, 1023.0) as u32;
        let gy = (((c[1] - bounds.min_y) / bh) * 1024.0).clamp(0.0, 1023.0) as u32;
        (gy / 16, gx / 16, gy, gx, b[0])
    });

    // Coalesce very small neighbouring buckets (avoids thousands of tiny draw calls on sparse rivers).
    let mut merged: Vec<Vec<usize>> = Vec::new();
    for b in buckets {
        if let Some(last) = merged.last_mut()
            && last.len() + b.len() <= target_faces
            && last.len() < target_faces / 3
        {
            last.extend(b);
            continue;
        }
        merged.push(b);
    }
    let tile_face_lists = merged;
    let bucket_ms = t1.elapsed().as_secs_f64() * 1000.0;

    // Parallel face-only tile bounds + parallel edge-to-tile BVH assignment.
    let t2 = Instant::now();
    let tile_bounds: Vec<TileAabb> = tile_face_lists
        .par_iter()
        .map(|faces| {
            let mut tb = TileAabb::empty();
            for &f in faces {
                for &n in mesh.face(f) {
                    let p = disp_xy[n as usize];
                    tb.include(p[0], p[1]);
                }
            }
            tb
        })
        .collect();
    let bvh = TileBvh::build(&tile_bounds);
    let edge_owners: Vec<usize> = if !tile_bounds.is_empty() {
        mesh.edges
            .par_iter()
            .map_init(
                || Vec::with_capacity(16),
                |query_hits, &[a, b]| {
                    let pa = disp_xy[a as usize];
                    let pb = disp_xy[b as usize];
                    let mx = (pa[0] + pb[0]) * 0.5;
                    let my = (pa[1] + pb[1]) * 0.5;
                    let pt = TileAabb {
                        min_x: mx,
                        min_y: my,
                        max_x: mx,
                        max_y: my,
                    };
                    bvh.query_visible(&pt, query_hits);
                    if let Some(&first) = query_hits.first() {
                        if query_hits.len() == 1 {
                            first
                        } else {
                            *query_hits
                                .iter()
                                .min_by(|&&t1, &&t2| {
                                    let c1 = tile_bounds[t1].center();
                                    let c2 = tile_bounds[t2].center();
                                    let d1 = (c1[0] - mx).powi(2) + (c1[1] - my).powi(2);
                                    let d2 = (c2[0] - mx).powi(2) + (c2[1] - my).powi(2);
                                    d1.partial_cmp(&d2).unwrap_or(std::cmp::Ordering::Equal)
                                })
                                .unwrap_or(&first)
                        }
                    } else {
                        (0..tile_bounds.len())
                            .min_by(|&t1, &t2| {
                                let c1 = tile_bounds[t1].center();
                                let c2 = tile_bounds[t2].center();
                                let d1 = (c1[0] - mx).powi(2) + (c1[1] - my).powi(2);
                                let d2 = (c2[0] - mx).powi(2) + (c2[1] - my).powi(2);
                                d1.partial_cmp(&d2).unwrap_or(std::cmp::Ordering::Equal)
                            })
                            .unwrap_or(0)
                    }
                },
            )
            .collect()
    } else {
        Vec::new()
    };
    let mut tile_edge_lists: Vec<Vec<usize>> = vec![Vec::new(); tile_face_lists.len()];
    for (ei, &owner) in edge_owners.iter().enumerate() {
        tile_edge_lists[owner].push(ei);
    }
    let edge_ms = t2.elapsed().as_secs_f64() * 1000.0;

    // Build per-tile compact vertex/index buffers + edge/node LOD stats in parallel.
    let t3 = Instant::now();
    let packed: Vec<(TileData, TileAabb, Vec<f64>)> = tile_face_lists
        .into_par_iter()
        .zip(tile_edge_lists.into_par_iter())
        .zip(tile_bounds.into_par_iter())
        .map(|((faces, edges), mut tb)| {
            for &ei in &edges {
                let [a, b] = mesh.edges[ei];
                tb.include(disp_xy[a as usize][0], disp_xy[a as usize][1]);
                tb.include(disp_xy[b as usize][0], disp_xy[b as usize][1]);
            }
            let origin = tb.center();
            let est_nodes = faces.len() + edges.len() / 2 + 16;
            let mut node_map = FastU32Map::with_capacity(est_nodes);
            let mut positions: Vec<[f32; 2]> = Vec::with_capacity(est_nodes);
            let mut local_to_node: Vec<u32> = Vec::with_capacity(est_nodes);
            let local_pos = |global: u32| -> [f32; 2] {
                let p = disp_xy[global as usize];
                [(p[0] - origin[0]) as f32, (p[1] - origin[1]) as f32]
            };
            let mut intern = |global: u32| -> u32 {
                if let Some(local) = node_map.get(global) {
                    return local;
                }
                let local = positions.len() as u32;
                positions.push(local_pos(global));
                local_to_node.push(global);
                node_map.insert(global, local);
                local
            };

            let mut tri_indices = Vec::with_capacity(faces.len() * 6);
            let mut face_corner_positions: Vec<[f32; 2]> = Vec::with_capacity(faces.len() * 6);
            let mut tri_face_ids: Vec<u32> = Vec::with_capacity(faces.len() * 2);
            for &f in &faces {
                let corners = mesh.face(f);
                if corners.len() < 3 {
                    continue;
                }
                let c0 = intern(corners[0]);
                for k in 1..(corners.len() - 1) {
                    let c1 = intern(corners[k]);
                    let c2 = intern(corners[k + 1]);
                    tri_indices.extend_from_slice(&[c0, c1, c2]);
                    face_corner_positions.push(local_pos(corners[0]));
                    face_corner_positions.push(local_pos(corners[k]));
                    face_corner_positions.push(local_pos(corners[k + 1]));
                    tri_face_ids.push(f as u32);
                }
            }

            let mut edge_indices = Vec::with_capacity(edges.len() * 2);
            let mut edge_vertex_positions: Vec<[f32; 2]> = Vec::with_capacity(edges.len() * 2);
            let mut edge_ids: Vec<u32> = Vec::with_capacity(edges.len());
            let mut tile_edge_lens = Vec::with_capacity(edges.len());
            for &ei in &edges {
                let [a, b] = mesh.edges[ei];
                let la = intern(a);
                let lb = intern(b);
                edge_indices.push(la);
                edge_indices.push(lb);
                edge_vertex_positions.push(local_pos(a));
                edge_vertex_positions.push(local_pos(b));
                edge_ids.push(ei as u32);
                let pa = disp_xy[a as usize];
                let pb = disp_xy[b as usize];
                let len = ((pb[0] - pa[0]).powi(2) + (pb[1] - pa[1]).powi(2)).sqrt();
                if len.is_finite() && len > 0.0 {
                    tile_edge_lens.push(len);
                }
            }
            tile_edge_lens.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let edge_len_median_m = percentile_sorted(&tile_edge_lens, 0.50);
            let edge_len_p90_m = percentile_sorted(&tile_edge_lens, 0.90);
            let node_spacing_median_m = edge_len_median_m;

            let td = TileData {
                origin,
                bounds: tb,
                positions,
                tri_indices,
                edge_indices,
                local_to_node,
                face_corner_positions,
                tri_face_ids,
                edge_vertex_positions,
                edge_ids,
                face_count: faces.len(),
                edge_count: edges.len(),
                edge_len_median_m,
                edge_len_p90_m,
                node_spacing_median_m,
            };
            (td, tb, tile_edge_lens)
        })
        .collect();

    let mut tiles = Vec::with_capacity(packed.len());
    let mut final_bounds = Vec::with_capacity(packed.len());
    let mut all_edge_lens: Vec<f64> = Vec::with_capacity(mesh.edge_count().min(200_000));
    for (td, tb, elens) in packed {
        if all_edge_lens.len() < 200_000 {
            let take = (200_000 - all_edge_lens.len()).min(elens.len());
            all_edge_lens.extend_from_slice(&elens[..take]);
        }
        final_bounds.push(tb);
        tiles.push(td);
    }
    all_edge_lens.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let global_median_edge_m = percentile_sorted(&all_edge_lens, 0.50);
    let bvh = TileBvh::build(&final_bounds);
    let pack_ms = t3.elapsed().as_secs_f64() * 1000.0;

    let t4 = Instant::now();
    let preview =
        build_preview_raster_impl(mesh, &disp_xy, bounds, [32, 114, 168], build_flat_mips);
    let preview_ms = t4.elapsed().as_secs_f64() * 1000.0;
    let total_ms = t_total.elapsed().as_secs_f64() * 1000.0;
    tracing::info!(
        "build_tiles: faces={} tiles={} disp={disp_ms:.1}ms bucket={bucket_ms:.1}ms edges={edge_ms:.1}ms pack={pack_ms:.1}ms preview={preview_ms:.1}ms total={total_ms:.1}ms",
        n_faces,
        tiles.len(),
    );

    MeshCpuTiles {
        bounds,
        tiles,
        bvh,
        preview,
        node_count: mesh.node_count(),
        face_count: mesh.face_count(),
        edge_count: mesh.edge_count(),
        global_median_edge_m,
        is_geographic: mesh.crs.is_geographic(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use d3d_core::{Bbox, Crs, MeshMetadata};
    use std::collections::BTreeMap;

    fn synthetic_sparse_grid() -> Mesh {
        // Two separated clusters simulating a sparse river / multi-scale grid:
        // cluster A: fine 10 m cells; cluster B: coarse 500 m cells far away.
        let mut node_xy = Vec::new();
        let mut face_offsets = vec![0u32];
        let mut face_nodes = Vec::new();
        let mut edges = Vec::new();

        let add_cluster = |ox: f64,
                           oy: f64,
                           nx: usize,
                           ny: usize,
                           step: f64,
                           node_xy: &mut Vec<[f64; 2]>,
                           face_offsets: &mut Vec<u32>,
                           face_nodes: &mut Vec<u32>,
                           edges: &mut Vec<[u32; 2]>| {
            let base = node_xy.len() as u32;
            for j in 0..=ny {
                for i in 0..=nx {
                    node_xy.push([ox + i as f64 * step, oy + j as f64 * step]);
                }
            }
            let row = (nx + 1) as u32;
            for j in 0..ny as u32 {
                for i in 0..nx as u32 {
                    let n0 = base + j * row + i;
                    let n1 = n0 + 1;
                    let n2 = n1 + row;
                    let n3 = n0 + row;
                    face_nodes.extend_from_slice(&[n0, n1, n2, n3]);
                    face_offsets.push(face_nodes.len() as u32);
                    edges.push([n0, n1]);
                    edges.push([n1, n2]);
                    edges.push([n2, n3]);
                    edges.push([n3, n0]);
                }
            }
        };

        add_cluster(
            0.0,
            0.0,
            8,
            8,
            10.0,
            &mut node_xy,
            &mut face_offsets,
            &mut face_nodes,
            &mut edges,
        );
        add_cluster(
            10_000.0,
            10_000.0,
            4,
            4,
            500.0,
            &mut node_xy,
            &mut face_offsets,
            &mut face_nodes,
            &mut edges,
        );

        Mesh {
            node_xy,
            node_z: None,
            node_z_missing: 0,
            face_offsets,
            face_nodes,
            edges,
            bbox: Bbox {
                min_x: 0.0,
                max_x: 12_000.0,
                min_y: 0.0,
                max_y: 12_000.0,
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
    fn sparse_tiles_have_no_empty_tiles_and_preserve_multiscale_lod() {
        let mesh = synthetic_sparse_grid();
        let cpu = build_tiles(&mesh, 256);
        assert!(!cpu.tiles.is_empty());
        assert!(cpu.tiles.iter().all(|t| t.face_count > 0));
        let total_faces: usize = cpu.tiles.iter().map(|t| t.face_count).sum();
        assert_eq!(total_faces, mesh.face_count());
        // Coalescing may merge two small synthetic clusters if target is big; verify LOD works:
        let max_p90 = cpu
            .tiles
            .iter()
            .map(|t| t.edge_len_p90_m)
            .fold(0.0f64, f64::max);
        assert!(max_p90 >= 499.0, "max_p90={max_p90}");
        // Preview raster empty background stays transparent (alpha == 0).
        let (pw, ph, ref rgba) = cpu.preview.mips[0];
        let mid_idx = (((ph / 2) * pw + (pw / 2)) * 4 + 3) as usize;
        assert_eq!(
            rgba[mid_idx], 0,
            "empty gap between clusters must be transparent"
        );
    }

    #[test]
    fn bvh_culling_finds_only_overlapping_tiles() {
        let bounds = vec![
            TileAabb {
                min_x: 0.0,
                min_y: 0.0,
                max_x: 10.0,
                max_y: 10.0,
            },
            TileAabb {
                min_x: 100.0,
                min_y: 100.0,
                max_x: 110.0,
                max_y: 110.0,
            },
            TileAabb {
                min_x: 500.0,
                min_y: 0.0,
                max_x: 510.0,
                max_y: 10.0,
            },
        ];
        let bvh = TileBvh::build(&bounds);
        let mut hits = Vec::new();
        bvh.query_visible(
            &TileAabb {
                min_x: 95.0,
                min_y: 95.0,
                max_x: 120.0,
                max_y: 120.0,
            },
            &mut hits,
        );
        assert_eq!(hits, vec![1]);
    }

    #[test]
    fn build_tiles_is_deterministic_across_runs() {
        let mesh = synthetic_sparse_grid();
        let a = build_tiles(&mesh, 256);
        let b = build_tiles(&mesh, 256);
        assert_eq!(a.tiles.len(), b.tiles.len());
        for (ta, tb) in a.tiles.iter().zip(b.tiles.iter()) {
            assert_eq!(ta.origin, tb.origin);
            assert_eq!(ta.face_count, tb.face_count);
            assert_eq!(ta.edge_count, tb.edge_count);
            assert_eq!(ta.tri_face_ids, tb.tri_face_ids);
            assert_eq!(ta.edge_ids, tb.edge_ids);
        }
        assert_eq!(a.global_median_edge_m, b.global_median_edge_m);
        assert_eq!(a.preview.mips[0].2, b.preview.mips[0].2);
    }
}
