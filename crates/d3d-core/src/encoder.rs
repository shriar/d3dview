//! Deterministic animation encoder engine (Phase 2, task126).
//!
//! Headless recorder used by `d3d-cli animate` and the GUI export dialog.
//! Callers stream raw RGBA8 frames of a fixed size; frames are hashed (FNV-1a 64)
//! and encoded to:
//! - MP4 (H.264/libx264, yuv420p, BT.709 tags, `+faststart`) via ffmpeg stdin pipe
//! - WebM (VP9/libvpx-vp9, constant-quality CRF) via ffmpeg stdin pipe
//! - GIF (two-pass palettegen/paletteuse via a temporary raw frame file) via ffmpeg
//! - PNG sequence (`frame_0001.png`, ...) written directly with the `png` crate
//!   (works without ffmpeg and is the recommended fallback when ffmpeg is absent).
//!
//! Missing ffmpeg returns a clear `D3dError::UnsupportedFormat`; callers should
//! retry with `AnimFormat::PngSequence`. `cancel()` (or dropping the encoder
//! without `finish()`) kills ffmpeg and removes partial outputs/temp files.

use std::collections::HashMap;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use crate::types::D3dError;

const FNV_OFFSET: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnimFormat {
    Mp4,
    Webm,
    Gif,
    PngSequence,
}

impl AnimFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Webm => "webm",
            Self::Gif => "gif",
            Self::PngSequence => "png_sequence",
        }
    }

    pub fn requires_ffmpeg(self) -> bool {
        !matches!(self, Self::PngSequence)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncoderOptions {
    pub format: AnimFormat,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// CRF quality (ignored for PNG sequence/GIF; x264/VP9 interpret it directly).
    pub quality: u8,
    /// Output file for MP4/WebM/GIF; output directory for `PngSequence`.
    pub out_path: PathBuf,
    /// Explicit ffmpeg executable; `None` searches `PATH`.
    pub ffmpeg_path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EncodeReport {
    pub out_path: PathBuf,
    pub format: String,
    pub frames: u32,
    pub duration_s: f64,
    /// Single-file formats: file size; PNG sequence: total bytes of PNG frames.
    pub bytes: u64,
    /// FNV-1a 64 (lower-case hex) over all pushed raw RGBA frame bytes.
    pub hash: String,
    /// Reserved for callers that fall back to PNG sequence; this engine returns
    /// `false` (it errors on missing ffmpeg and the caller chooses the fallback).
    pub used_fallback: bool,
}

/// Which ffmpeg command `build_ffmpeg_args` should produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FfmpegPass<'a> {
    /// Single-pass MP4/WebM command (input `-` = raw RGBA stdin).
    Single,
    /// GIF pass 1: generate a palette PNG at `palette` from raw input.
    GifPaletteGen { palette: &'a Path },
    /// GIF pass 2: apply `palette` to raw input and write the GIF.
    GifPaletteUse { palette: &'a Path },
}

/// Builds the ffmpeg argument vector (excluding the executable itself).
///
/// `input` is `"-"` for stdin streaming (MP4/WebM) or a raw RGBA file path (GIF passes).
/// Returns an empty vector for `PngSequence` or mismatched pass/format combinations.
pub fn build_ffmpeg_args(opts: &EncoderOptions, input: &str, pass: FfmpegPass<'_>) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    let push = |args: &mut Vec<String>, items: &[&str]| {
        args.extend(items.iter().map(|s| (*s).to_string()));
    };
    match (opts.format, pass) {
        (AnimFormat::Mp4, FfmpegPass::Single) => {
            push(
                &mut args,
                &["-y", "-hide_banner", "-loglevel", "error", "-nostats"],
            );
            push(
                &mut args,
                &[
                    "-f",
                    "rawvideo",
                    "-pix_fmt",
                    "rgba",
                    "-s",
                    &format!("{}x{}", opts.width, opts.height),
                    "-r",
                    &opts.fps.to_string(),
                    "-i",
                    input,
                    "-an",
                    "-vf",
                    "scale=trunc(iw/2)*2:trunc(ih/2)*2,format=yuv420p",
                    "-color_primaries",
                    "bt709",
                    "-color_trc",
                    "bt709",
                    "-colorspace",
                    "bt709",
                    "-c:v",
                    "libx264",
                    "-preset",
                    "medium",
                    "-crf",
                    &opts.quality.to_string(),
                    "-pix_fmt",
                    "yuv420p",
                    "-movflags",
                    "+faststart",
                    &opts.out_path.to_string_lossy(),
                ],
            );
        }
        (AnimFormat::Webm, FfmpegPass::Single) => {
            push(
                &mut args,
                &["-y", "-hide_banner", "-loglevel", "error", "-nostats"],
            );
            push(
                &mut args,
                &[
                    "-f",
                    "rawvideo",
                    "-pix_fmt",
                    "rgba",
                    "-s",
                    &format!("{}x{}", opts.width, opts.height),
                    "-r",
                    &opts.fps.to_string(),
                    "-i",
                    input,
                    "-an",
                    "-vf",
                    "scale=trunc(iw/2)*2:trunc(ih/2)*2",
                    "-c:v",
                    "libvpx-vp9",
                    "-b:v",
                    "0",
                    "-crf",
                    &opts.quality.to_string(),
                    "-pix_fmt",
                    "yuv420p",
                    &opts.out_path.to_string_lossy(),
                ],
            );
        }
        (AnimFormat::Gif, FfmpegPass::GifPaletteGen { palette }) => {
            push(
                &mut args,
                &["-y", "-hide_banner", "-loglevel", "error", "-nostats"],
            );
            push(
                &mut args,
                &[
                    "-f",
                    "rawvideo",
                    "-pix_fmt",
                    "rgba",
                    "-s",
                    &format!("{}x{}", opts.width, opts.height),
                    "-r",
                    &opts.fps.to_string(),
                    "-i",
                    input,
                    "-vf",
                    "palettegen",
                    &palette.to_string_lossy(),
                ],
            );
        }
        (AnimFormat::Gif, FfmpegPass::GifPaletteUse { palette }) => {
            push(
                &mut args,
                &["-y", "-hide_banner", "-loglevel", "error", "-nostats"],
            );
            push(
                &mut args,
                &[
                    "-f",
                    "rawvideo",
                    "-pix_fmt",
                    "rgba",
                    "-s",
                    &format!("{}x{}", opts.width, opts.height),
                    "-r",
                    &opts.fps.to_string(),
                    "-i",
                    input,
                    "-i",
                    &palette.to_string_lossy(),
                    "-lavfi",
                    "[0:v][1:v]paletteuse",
                    "-loop",
                    "0",
                    &opts.out_path.to_string_lossy(),
                ],
            );
        }
        _ => {}
    }
    args
}

// ---------------------------------------------------------------------------
// ffmpeg probing (cached)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct FfmpegProbe {
    ok: bool,
    libx264: bool,
    libvpx_vp9: bool,
    gif: bool,
}

static FFMPEG_CACHE: OnceLock<Mutex<HashMap<PathBuf, FfmpegProbe>>> = OnceLock::new();

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let cand = dir.join(name);
        if is_executable(&cand) {
            return Some(cand);
        }
    }
    None
}

fn resolve_ffmpeg(requested: Option<&Path>) -> Option<PathBuf> {
    match requested {
        Some(p) if p.as_os_str().is_empty() => None,
        Some(p) if p.exists() => p.is_file().then(|| p.to_path_buf()),
        Some(p) if p.components().count() == 1 => p.to_str().and_then(find_in_path),
        Some(_) => None,
        None => find_in_path("ffmpeg"),
    }
}

fn run_probe(program: &Path) -> FfmpegProbe {
    let version = Command::new(program)
        .args(["-hide_banner", "-version"])
        .output();
    if !matches!(&version, Ok(o) if o.status.success()) {
        return FfmpegProbe::default();
    }
    let encoders = Command::new(program)
        .args(["-hide_banner", "-encoders"])
        .output();
    let Ok(encoders) = encoders else {
        return FfmpegProbe::default();
    };
    if !encoders.status.success() {
        return FfmpegProbe::default();
    }
    let text = String::from_utf8_lossy(&encoders.stdout).to_ascii_lowercase();
    let has = |name: &str| {
        text.lines()
            .any(|line| line.split_whitespace().nth(1) == Some(name))
    };
    FfmpegProbe {
        ok: true,
        libx264: has("libx264"),
        libvpx_vp9: has("libvpx-vp9"),
        gif: has("gif"),
    }
}

fn probe_ffmpeg(path: Option<&Path>) -> (Option<PathBuf>, FfmpegProbe) {
    let resolved = resolve_ffmpeg(path);
    let key = resolved
        .clone()
        .unwrap_or_else(|| PathBuf::from("<missing ffmpeg>"));
    let cache = FFMPEG_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(map) = cache.lock()
        && let Some(hit) = map.get(&key)
    {
        return (resolved, hit.clone());
    }
    let probe = match &resolved {
        Some(p) => run_probe(p),
        None => FfmpegProbe::default(),
    };
    if let Ok(mut map) = cache.lock() {
        map.insert(key, probe.clone());
    }
    (resolved, probe)
}

fn ffmpeg_missing(opts: &EncoderOptions) -> D3dError {
    D3dError::UnsupportedFormat(format!(
        "ffmpeg is not available for {} (set EncoderOptions.ffmpeg_path or install ffmpeg with libx264/libvpx-vp9/gif); use AnimFormat::PngSequence fallback",
        opts.format.as_str()
    ))
}

fn codec_missing(opts: &EncoderOptions, codec: &str) -> D3dError {
    D3dError::UnsupportedFormat(format!(
        "ffmpeg lacks the `{codec}` encoder required for {}; use AnimFormat::PngSequence fallback",
        opts.format.as_str()
    ))
}

// ---------------------------------------------------------------------------
// Temp cleanup
// ---------------------------------------------------------------------------

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Result<Self, D3dError> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "d3d-encoder-{}-{}-{}-{}",
            std::process::id(),
            tag,
            nanos,
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path)?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

// ---------------------------------------------------------------------------
// Encoder
// ---------------------------------------------------------------------------

struct FfmpegState {
    child: Child,
    stdin: Option<ChildStdin>,
    out_path: PathBuf,
}

struct GifState {
    raw: Option<BufWriter<std::fs::File>>,
    temp: TempDir,
    out_path: PathBuf,
}

struct PngState {
    dir: PathBuf,
    created_dir: bool,
    written: Vec<PathBuf>,
    bytes: u64,
}

enum EncoderInner {
    Ffmpeg(FfmpegState),
    Gif(GifState),
    Png(PngState),
}

pub struct Encoder {
    opts: EncoderOptions,
    ffmpeg: Option<PathBuf>,
    frame_bytes: usize,
    frames: u32,
    hash: u64,
    inner: Option<EncoderInner>,
}

fn fnv_update(mut hash: u64, data: &[u8]) -> u64 {
    for &b in data {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

fn write_png_frame(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<u64, D3dError> {
    let file = std::fs::File::create(path)?;
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder
        .write_header()
        .map_err(|e| D3dError::Other(format!("PNG encode error: {e}")))?;
    png_writer
        .write_image_data(rgba)
        .map_err(|e| D3dError::Other(format!("PNG encode error: {e}")))?;
    png_writer
        .finish()
        .map_err(|e| D3dError::Other(format!("PNG encode error: {e}")))?;
    Ok(std::fs::metadata(path)?.len())
}

fn run_ffmpeg(program: &Path, args: &[String]) -> Result<(), D3dError> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| D3dError::Other(format!("failed to run ffmpeg: {e}")))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(D3dError::Other(format!(
            "ffmpeg failed ({}): {}",
            output.status,
            err.trim()
        )));
    }
    Ok(())
}

impl Encoder {
    /// Probes ffmpeg (`-version` + `-encoders`) with a process-wide cache.
    /// `None` searches `PATH` for `ffmpeg`.
    pub fn ffmpeg_available(path: Option<&Path>) -> bool {
        probe_ffmpeg(path).1.ok
    }

    pub fn start(opts: EncoderOptions) -> Result<Self, D3dError> {
        if opts.width == 0 || opts.height == 0 {
            return Err(D3dError::BadArgs(
                "encoder width and height must be greater than zero".into(),
            ));
        }
        if opts.fps == 0 {
            return Err(D3dError::BadArgs(
                "encoder fps must be greater than zero".into(),
            ));
        }
        let frame_bytes = (opts.width as usize)
            .checked_mul(opts.height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| D3dError::BadArgs("encoder frame size overflows usize".into()))?;

        let mut encoder = Encoder {
            opts,
            ffmpeg: None,
            frame_bytes,
            frames: 0,
            hash: FNV_OFFSET,
            inner: None,
        };

        match encoder.opts.format {
            AnimFormat::PngSequence => {
                let dir = encoder.opts.out_path.clone();
                let existed = dir.exists();
                if existed && !dir.is_dir() {
                    return Err(D3dError::BadArgs(format!(
                        "PNG sequence output path is not a directory: {}",
                        dir.display()
                    )));
                }
                std::fs::create_dir_all(&dir)?;
                encoder.inner = Some(EncoderInner::Png(PngState {
                    dir,
                    created_dir: !existed,
                    written: Vec::new(),
                    bytes: 0,
                }));
            }
            AnimFormat::Mp4 | AnimFormat::Webm | AnimFormat::Gif => {
                if encoder.opts.out_path.is_dir() {
                    return Err(D3dError::BadArgs(format!(
                        "encoder output path is a directory: {}",
                        encoder.opts.out_path.display()
                    )));
                }
                let (resolved, probe) = probe_ffmpeg(encoder.opts.ffmpeg_path.as_deref());
                let Some(program) = resolved else {
                    return Err(ffmpeg_missing(&encoder.opts));
                };
                if !probe.ok {
                    return Err(ffmpeg_missing(&encoder.opts));
                }
                match encoder.opts.format {
                    AnimFormat::Mp4 if !probe.libx264 => {
                        return Err(codec_missing(&encoder.opts, "libx264"));
                    }
                    AnimFormat::Webm if !probe.libvpx_vp9 => {
                        return Err(codec_missing(&encoder.opts, "libvpx-vp9"));
                    }
                    AnimFormat::Gif if !probe.gif => {
                        return Err(codec_missing(&encoder.opts, "gif"));
                    }
                    _ => {}
                }
                if let Some(parent) = encoder.opts.out_path.parent()
                    && !parent.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(parent)?;
                }
                encoder.ffmpeg = Some(program.clone());
                match encoder.opts.format {
                    AnimFormat::Gif => {
                        let temp = TempDir::new("gif")?;
                        let raw_path = temp.path().join("frames.rgba");
                        let raw = std::fs::File::create(&raw_path)?;
                        encoder.inner = Some(EncoderInner::Gif(GifState {
                            raw: Some(BufWriter::new(raw)),
                            temp,
                            out_path: encoder.opts.out_path.clone(),
                        }));
                    }
                    _ => {
                        let args = build_ffmpeg_args(&encoder.opts, "-", FfmpegPass::Single);
                        let mut child = Command::new(&program)
                            .args(&args)
                            .stdin(Stdio::piped())
                            .stdout(Stdio::null())
                            .stderr(Stdio::piped())
                            .spawn()
                            .map_err(|e| {
                                D3dError::Other(format!(
                                    "failed to spawn ffmpeg `{}`: {e}",
                                    program.display()
                                ))
                            })?;
                        let stdin = child.stdin.take();
                        encoder.inner = Some(EncoderInner::Ffmpeg(FfmpegState {
                            child,
                            stdin,
                            out_path: encoder.opts.out_path.clone(),
                        }));
                    }
                }
            }
        }
        Ok(encoder)
    }

    /// Pushes one raw RGBA8 frame (`width * height * 4` bytes).
    pub fn push_frame(&mut self, rgba: &[u8]) -> Result<(), D3dError> {
        if rgba.len() != self.frame_bytes {
            return Err(D3dError::BadArgs(format!(
                "frame has {} bytes, expected {} ({}x{} RGBA)",
                rgba.len(),
                self.frame_bytes,
                self.opts.width,
                self.opts.height
            )));
        }
        let Some(inner) = self.inner.as_mut() else {
            return Err(D3dError::Other("encoder is already closed".into()));
        };
        match inner {
            EncoderInner::Ffmpeg(state) => {
                let stdin = state
                    .stdin
                    .as_mut()
                    .ok_or_else(|| D3dError::Other("ffmpeg stdin is closed".into()))?;
                stdin.write_all(rgba).map_err(|e| {
                    D3dError::Other(format!("failed writing frame to ffmpeg stdin: {e}"))
                })?;
            }
            EncoderInner::Gif(state) => {
                let raw = state
                    .raw
                    .as_mut()
                    .ok_or_else(|| D3dError::Other("GIF spool file is closed".into()))?;
                raw.write_all(rgba)?;
            }
            EncoderInner::Png(state) => {
                let next = self
                    .frames
                    .checked_add(1)
                    .ok_or_else(|| D3dError::BadArgs("frame count exceeds u32::MAX".into()))?;
                let path = state.dir.join(format!("frame_{next:04}.png"));
                let len = write_png_frame(&path, self.opts.width, self.opts.height, rgba)?;
                state.bytes += len;
                state.written.push(path);
            }
        }
        self.hash = fnv_update(self.hash, rgba);
        self.frames = self
            .frames
            .checked_add(1)
            .ok_or_else(|| D3dError::BadArgs("frame count exceeds u32::MAX".into()))?;
        Ok(())
    }

    pub fn frames_written(&self) -> u32 {
        self.frames
    }

    fn make_report(&self, bytes: u64) -> EncodeReport {
        EncodeReport {
            out_path: self.opts.out_path.clone(),
            format: self.opts.format.as_str().to_string(),
            frames: self.frames,
            duration_s: f64::from(self.frames) / f64::from(self.opts.fps),
            bytes,
            hash: format!("{:016x}", self.hash),
            used_fallback: false,
        }
    }

    pub fn finish(mut self) -> Result<EncodeReport, D3dError> {
        let Some(inner) = self.inner.take() else {
            return Err(D3dError::Other("encoder is already closed".into()));
        };
        if self.frames == 0 {
            cleanup_inner(inner, &self.opts);
            return Err(D3dError::BadArgs("no frames were pushed".into()));
        }
        match inner {
            EncoderInner::Png(state) => {
                let report = self.make_report(state.bytes);
                Ok(report)
            }
            EncoderInner::Ffmpeg(mut state) => {
                drop(state.stdin.take());
                let output = state.child.wait_with_output().map_err(|e| {
                    let _ = std::fs::remove_file(&state.out_path);
                    D3dError::Other(format!("failed waiting for ffmpeg: {e}"))
                })?;
                if !output.status.success() {
                    let err = String::from_utf8_lossy(&output.stderr);
                    let _ = std::fs::remove_file(&state.out_path);
                    return Err(D3dError::Other(format!(
                        "ffmpeg failed ({}): {}",
                        output.status,
                        err.trim()
                    )));
                }
                let bytes = match std::fs::metadata(&state.out_path) {
                    Ok(meta) if meta.len() > 0 => meta.len(),
                    _ => {
                        let _ = std::fs::remove_file(&state.out_path);
                        return Err(D3dError::Other(format!(
                            "ffmpeg did not produce output {}",
                            state.out_path.display()
                        )));
                    }
                };
                Ok(self.make_report(bytes))
            }
            EncoderInner::Gif(mut state) => {
                if let Some(mut raw) = state.raw.take() {
                    raw.flush()?;
                    drop(raw);
                }
                let raw_path = state.temp.path().join("frames.rgba");
                let palette_path = state.temp.path().join("palette.png");
                let program = self
                    .ffmpeg
                    .clone()
                    .ok_or_else(|| D3dError::Other("ffmpeg path missing".into()))?;
                let raw_str = raw_path.to_string_lossy().into_owned();
                let gen_args = build_ffmpeg_args(
                    &self.opts,
                    &raw_str,
                    FfmpegPass::GifPaletteGen {
                        palette: &palette_path,
                    },
                );
                if let Err(e) = run_ffmpeg(&program, &gen_args) {
                    let _ = std::fs::remove_file(&state.out_path);
                    return Err(e);
                }
                let use_args = build_ffmpeg_args(
                    &self.opts,
                    &raw_str,
                    FfmpegPass::GifPaletteUse {
                        palette: &palette_path,
                    },
                );
                if let Err(e) = run_ffmpeg(&program, &use_args) {
                    let _ = std::fs::remove_file(&state.out_path);
                    return Err(e);
                }
                let bytes = match std::fs::metadata(&state.out_path) {
                    Ok(meta) if meta.len() > 0 => meta.len(),
                    _ => {
                        let _ = std::fs::remove_file(&state.out_path);
                        return Err(D3dError::Other(format!(
                            "ffmpeg did not produce output {}",
                            state.out_path.display()
                        )));
                    }
                };
                Ok(self.make_report(bytes))
            }
        }
    }

    /// Kills any running ffmpeg process and deletes partial outputs/temp files.
    pub fn cancel(mut self) {
        if let Some(inner) = self.inner.take() {
            cleanup_inner(inner, &self.opts);
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.take() {
            cleanup_inner(inner, &self.opts);
        }
    }
}

fn cleanup_inner(inner: EncoderInner, opts: &EncoderOptions) {
    match inner {
        EncoderInner::Ffmpeg(mut state) => {
            drop(state.stdin.take());
            let _ = state.child.kill();
            let _ = state.child.wait();
            let _ = std::fs::remove_file(&opts.out_path);
        }
        EncoderInner::Gif(mut state) => {
            drop(state.raw.take());
            drop(state.temp);
            let _ = std::fs::remove_file(&opts.out_path);
        }
        EncoderInner::Png(state) => {
            for p in &state.written {
                let _ = std::fs::remove_file(p);
            }
            if state.created_dir {
                let _ = std::fs::remove_dir(&state.dir);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path(tag: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "d3d-encoder-test-{}-{}-{}-{}",
            std::process::id(),
            tag,
            nanos,
            N.fetch_add(1, Ordering::Relaxed)
        ))
    }

    fn make_frames(w: u32, h: u32, n: u32) -> Vec<Vec<u8>> {
        (0..n)
            .map(|i| {
                let mut frame = Vec::with_capacity((w * h * 4) as usize);
                for y in 0..h {
                    for x in 0..w {
                        let r = (x * 255 / w.max(1)) as u8;
                        let g = (y * 255 / h.max(1)) as u8;
                        let b = ((i * 37) % 256) as u8;
                        frame.extend_from_slice(&[r, g, b, 255]);
                    }
                }
                frame
            })
            .collect()
    }

    fn expected_hash(frames: &[Vec<u8>]) -> String {
        let mut h = FNV_OFFSET;
        for f in frames {
            h = fnv_update(h, f);
        }
        format!("{h:016x}")
    }

    fn base_opts(format: AnimFormat, out_path: PathBuf) -> EncoderOptions {
        EncoderOptions {
            format,
            width: 64,
            height: 48,
            fps: 12,
            quality: 30,
            out_path,
            ffmpeg_path: None,
        }
    }

    #[test]
    fn ffmpeg_args_cover_required_flags() {
        let mp4 = base_opts(AnimFormat::Mp4, PathBuf::from("/tmp/out.mp4"));
        let args = build_ffmpeg_args(&mp4, "-", FfmpegPass::Single);
        let joined = args.join(" ");
        assert_eq!(args.last().map(String::as_str), Some("/tmp/out.mp4"));
        assert!(joined.contains("-f rawvideo -pix_fmt rgba -s 64x48 -r 12 -i -"));
        assert!(joined.contains("-an"));
        assert!(joined.contains(
            "-vf scale=trunc(iw/2)*2:trunc(ih/2)*2,format=yuv420p -color_primaries bt709 -color_trc bt709 -colorspace bt709"
        ));
        assert!(
            joined.contains(
                "-c:v libx264 -preset medium -crf 30 -pix_fmt yuv420p -movflags +faststart"
            )
        );

        let webm = base_opts(AnimFormat::Webm, PathBuf::from("/tmp/out.webm"));
        let wargs = build_ffmpeg_args(&webm, "-", FfmpegPass::Single);
        let wjoined = wargs.join(" ");
        assert!(wjoined.contains("-f rawvideo -pix_fmt rgba -s 64x48 -r 12 -i -"));
        assert!(wjoined.contains("-c:v libvpx-vp9 -b:v 0 -crf 30 -pix_fmt yuv420p"));
        assert!(!wjoined.contains("libx264"));
        assert_eq!(wargs.last().map(String::as_str), Some("/tmp/out.webm"));

        let gif = base_opts(AnimFormat::Gif, PathBuf::from("/tmp/out.gif"));
        let palette = Path::new("/tmp/pal.png");
        let gen_args = build_ffmpeg_args(
            &gif,
            "/tmp/frames.rgba",
            FfmpegPass::GifPaletteGen { palette },
        )
        .join(" ");
        assert!(gen_args.contains("-i /tmp/frames.rgba"));
        assert!(gen_args.contains("-vf palettegen /tmp/pal.png"));
        let use_args = build_ffmpeg_args(
            &gif,
            "/tmp/frames.rgba",
            FfmpegPass::GifPaletteUse { palette },
        )
        .join(" ");
        assert!(use_args.contains("-i /tmp/frames.rgba -i /tmp/pal.png"));
        assert!(use_args.contains("-lavfi [0:v][1:v]paletteuse"));
        assert!(use_args.contains("-loop 0 /tmp/out.gif"));

        let png = base_opts(AnimFormat::PngSequence, PathBuf::from("/tmp/dir"));
        assert!(build_ffmpeg_args(&png, "-", FfmpegPass::Single).is_empty());
    }

    #[test]
    fn frame_length_is_validated_and_cancel_cleans_png_dir() {
        let dir = temp_path("png-invalid");
        let mut enc = Encoder::start(base_opts(AnimFormat::PngSequence, dir.clone())).unwrap();
        let err = enc.push_frame(&[0u8; 10]).unwrap_err();
        assert!(matches!(err, D3dError::BadArgs(_)), "{err}");
        assert_eq!(enc.frames_written(), 0);
        enc.cancel();
        assert!(!dir.exists());
    }

    #[test]
    fn png_sequence_is_deterministic() {
        let frames = make_frames(64, 48, 6);
        let dir1 = temp_path("png1");
        let dir2 = temp_path("png2");
        let mut enc1 = Encoder::start(base_opts(AnimFormat::PngSequence, dir1.clone())).unwrap();
        for f in &frames {
            enc1.push_frame(f).unwrap();
        }
        assert_eq!(enc1.frames_written(), 6);
        let r1 = enc1.finish().unwrap();

        let mut enc2 = Encoder::start(base_opts(AnimFormat::PngSequence, dir2.clone())).unwrap();
        for f in &frames {
            enc2.push_frame(f).unwrap();
        }
        let r2 = enc2.finish().unwrap();

        assert_eq!(r1.format, "png_sequence");
        assert_eq!(r1.frames, 6);
        assert!((r1.duration_s - 0.5).abs() < 1e-9);
        assert_eq!(r1.hash, expected_hash(&frames));
        assert_eq!(r1.hash, r2.hash);
        assert_eq!(r1.bytes, r2.bytes);
        assert!(r1.bytes > 0);
        assert!(!r1.used_fallback);
        assert_eq!(r1.out_path, dir1);
        for i in 1..=6 {
            let name = format!("frame_{i:04}.png");
            let a = std::fs::read(dir1.join(&name)).unwrap();
            let b = std::fs::read(dir2.join(&name)).unwrap();
            assert_eq!(a, b, "{name} differs between runs");
        }
        let _ = std::fs::remove_dir_all(&dir1);
        let _ = std::fs::remove_dir_all(&dir2);
    }

    #[test]
    fn missing_ffmpeg_errors_clearly_and_png_still_works() {
        let bad = PathBuf::from("/definitely/not/a/real/ffmpeg-binary");
        assert!(!Encoder::ffmpeg_available(Some(&bad)));
        let out = temp_path("missing").with_extension("mp4");
        let opts = EncoderOptions {
            ffmpeg_path: Some(bad.clone()),
            ..base_opts(AnimFormat::Mp4, out.clone())
        };
        let err = match Encoder::start(opts) {
            Ok(_) => panic!("expected missing ffmpeg to fail"),
            Err(e) => e,
        };
        assert!(matches!(err, D3dError::UnsupportedFormat(_)), "{err}");
        assert!(err.to_string().contains("PngSequence"));
        assert!(!out.exists());

        // PNG sequence never needs ffmpeg, even with a bogus ffmpeg_path.
        let dir = temp_path("png-noffmpeg");
        let opts = EncoderOptions {
            ffmpeg_path: Some(bad),
            ..base_opts(AnimFormat::PngSequence, dir.clone())
        };
        let mut enc = Encoder::start(opts).unwrap();
        enc.push_frame(&make_frames(64, 48, 1)[0]).unwrap();
        let report = enc.finish().unwrap();
        assert_eq!(report.frames, 1);
        assert!(dir.join("frame_0001.png").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ffmpeg_outputs_mp4_webm_gif_and_cancel() {
        if !Encoder::ffmpeg_available(None) {
            eprintln!("skipping ffmpeg encoder test: ffmpeg not available");
            return;
        }
        let frames = make_frames(64, 48, 8);
        let want_hash = expected_hash(&frames);
        let dir = temp_path("codecs");
        std::fs::create_dir_all(&dir).unwrap();
        for (fmt, ext, want_format) in [
            (AnimFormat::Mp4, "mp4", "mp4"),
            (AnimFormat::Webm, "webm", "webm"),
            (AnimFormat::Gif, "gif", "gif"),
        ] {
            let out = dir.join(format!("out.{ext}"));
            let mut enc = Encoder::start(base_opts(fmt, out.clone())).unwrap();
            for f in &frames {
                enc.push_frame(f).unwrap();
            }
            assert_eq!(enc.frames_written(), 8);
            let report = enc.finish().unwrap();
            assert_eq!(report.format, want_format);
            assert_eq!(report.frames, 8);
            assert!((report.duration_s - 8.0 / 12.0).abs() < 1e-9);
            assert_eq!(report.hash, want_hash);
            assert!(report.bytes > 0);
            assert_eq!(report.out_path, out);
            let meta = std::fs::metadata(&out).unwrap();
            assert!(meta.len() > 0);
            assert_eq!(meta.len(), report.bytes);
            assert!(!report.used_fallback);
            eprintln!(
                "{want_format}: {} bytes, hash {}",
                report.bytes, report.hash
            );
        }

        // Cancel kills ffmpeg and removes the partial output file.
        let cancel_out = dir.join("cancel.mp4");
        let mut enc = Encoder::start(base_opts(AnimFormat::Mp4, cancel_out.clone())).unwrap();
        enc.push_frame(&frames[0]).unwrap();
        enc.cancel();
        assert!(!cancel_out.exists());

        // GIF cancel removes spool/temp state and partial output.
        let gif_cancel = dir.join("cancel.gif");
        let mut enc = Encoder::start(base_opts(AnimFormat::Gif, gif_cancel.clone())).unwrap();
        enc.push_frame(&frames[0]).unwrap();
        enc.cancel();
        assert!(!gif_cancel.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
