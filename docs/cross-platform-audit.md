# Cross-platform & robustness source audit (M6 step 1)

**Date:** 2026-12-28 · **Auditor:** t23 (read-only) · **Snapshot:** working tree at 03:28 UTC
(t20 was editing `d3d-app`/`d3d-render`/`README`; line numbers are from that snapshot).
**Method:** source inspection + targeted headless runs of `./target/debug/d3d-cli` and
`./target/debug/d3dview` (`D3D_SMOKE_SECS=1..2`, fresh `XDG_*`); no source files changed.

## Scope

- Linux v0.1.0 release (`d3dview` GUI + `d3d-cli` + `d3d-core` + `d3d-render`).
- Windows/macOS portability is **deferred to task122**; only obvious hazards are listed in
  "Deferred to task122" (no Windows runtime testing done).
- Read-only audit; all findings below are unrepaired (see "Fixed items").

## Checked areas

- **Paths/launchers:** string-built paths, hardcoded `/` or `\`, `Path::join`/`split_paths`,
  extension checks (`to_ascii_lowercase`, `eq_ignore_ascii_case`), `display().to_string()`
  lossiness, workspace-relative source resolution, `rfd` file dialogs, `packaging/d3dview.desktop`.
- **UTF-8 slicing:** byte-index string slicing (`&s[..n]`, `split_at`), truncation helpers,
  attribute/CRS text parsing, `.pli` name/comment parsing.
- **`.pli` parser:** CRLF/LF, 2–3 columns, comments/blanks, empty file, truncated block,
  invalid UTF-8, huge point count, non-UTF-8 path (runtime smoke with `d3dview <file>.pli`).
- **NetCDF/UGRID:** attribute-driven discovery, `start_index`, `_FillValue`/NaN, ragged faces,
  derived edges, malformed/non-NetCDF files, NETCDF3/NETCDF4 containers, CRS hints.
- **Panics/overflow:** `unwrap`/`expect`/`panic!` outside tests/benches/examples; indexing;
  `std::env::args()`; stdout EPIPE; integer casts (`as u32`/`usize`/`i32`) on large grids.
- **CLI args:** `d3d-cli` clap flags (`--json`, `--timeout`, `--backend`, `--adapter`,
  `--no-timing`, `--describe`); `d3dview` positional files, `--quality`, `--backend`,
  `--flag=value`, unknown flags, `D3D_ADAPTER`.
- **Window chrome:** `with_title`, About dialog presence, version/filename in title.
- **Logging/panic hook:** log dirs, rotation, crash-log writes.

## Findings

| Severity | File:line | Description | Suggested fix |
|---|---|---|---|
| High | `crates/d3d-core/src/pli.rs:73` | Unchecked `i + n` on file-controlled point count. Verified: `.pli` header `18446744073709551615 2` panics `attempt to add with overflow`, `d3dview` exits 101 (`crash-d3dview-*.log`). Release build wraps, passes the length check, then allocates `Vec::with_capacity(n)` (line 78) and indexes `lines[i + p]`. | Use `i.checked_add(n)` and reject `n > lines.len() - i` (or absurd cap) with `D3dError::Corrupt` **before** `with_capacity`. |
| Medium | `crates/d3d-app/src/main.rs:26` · `crates/d3d-cli/src/main.rs:2008` | `std::env::args()` panics on non-UTF-8 argv. Verified: `d3dview /tmp/..._\xff.nc` exits 101; `d3d-cli inspect /tmp/..._\xff.nc` (no `--json`, or non-UTF-8 arg before `--json`) exits 101. `d3d-cli --json ...` happens to short-circuit before the bad arg. | Use `std::env::args_os()` (`OsStr` compare for `--json`; push `OsString` paths in `d3dview`), or reject non-UTF-8 args with exit 2. |
| Medium | `crates/d3d-cli/src/main.rs:265-270, 1994-2002` | `println!`/`print_json` panic on closed stdout (Broken pipe). Verified: piping `--json describe` or `inspect` into an immediately closed pipe exits 101 and writes a crash log (`failed printing to stdout: Broken pipe`). | Write with locked stdout + `writeln!`; treat `io::ErrorKind::BrokenPipe` as clean exit 0. |
| Medium | `crates/d3d-app/src/main.rs:28-46, 62-65` | GUI arg handling: invalid/missing `--quality` or unknown `--backend` is silently ignored (and a bad second `--quality` clears a valid one); `--backend cpu` discards `prefer_cpu` (`let Ok((backends, _)) = parse_backend(...)`) so it enables Vulkan/GL but does **not** require a Cpu adapter (unlike `d3d-cli`); `--flag=value` and unknown flags ignored; no `--help`/`--version`. | Parse explicitly and exit 2 with a message on bad values; apply `prefer_cpu` via `native_adapter_selector`/`pick_adapter_from`; support `--help`/`--version`. |
| Medium | `crates/d3d-cli/src/main.rs:291-305` (callers 348, 394-465, 956) | `--timeout` only feeds `ReadOptions` for mesh loads. Verified: `--timeout 0 inspect`, `probe`, and `workspace *` exit 0 (not 8); `stats`/`validate`/`query`/`render` exit 8. `render` also ignores cancel after `read_ugrid` (tiling/GPU). Related: `ExitCode::CrsMismatch` (4) is never emitted anywhere in the CLI (`crates/d3d-core/src/types.rs:67` is the only reference). | Thread `CancelToken` through `inspect_dataset`/`read_node_bbox`/`probe_netcdf`, tiling/upload, and workspace ops; or document the limitation. Add a CLI CRS-compat check or drop exit 4 from the CLI contract. |
| Medium | `crates/d3d-core/src/types.rs:114-132, 156-157` · `crates/d3d-app/src/app.rs:974` | `StyleSpec` derives `Default` → `opacity: 0.0, edge_width: 0.0, point_size: 0.0`; `LayerSpec.style` is `#[serde(default)]`. A valid `.d3dv.json` layer omitting `style` gets opacity 0.0 → GUI clamps to 5 % (`opacity.clamp(0.05, 1.0)`, nearly invisible); CLI render falls back to 1.0 only because of its `> 0.0` filter; `workspace add-layer` leaves edge/point size 0.0. | Implement `Default for StyleSpec` with `opacity: 1.0` and sane width/size defaults (or per-field serde defaults); align GUI clamp with CLI. |
| Low | `crates/d3d-app/src/workspace_mgr.rs:91-96` · `crates/d3d-cli/src/main.rs:443, 1868` · `crates/d3d-app/src/app.rs` recent push | Paths are persisted/compared via `display().to_string()` (lossy UTF-8 replacement) for workspace `source`, CLI JSON `file`, recents and `canonical_key`. Non-UTF-8 Linux paths can collide or fail to relink. | Keep `PathBuf`/`OsString` internally; require UTF-8 for JSON strings with a clear error, or encode paths safely. |
| Low | `crates/d3d-app/src/app.rs:354-365, 467-536` | `.pli` parsing (mmap + parse) and workspace loading run synchronously on the UI thread; large `.pli` overlays block the frame loop (>16 ms budget). Empty `.pli` is accepted as a 0-block layer (smoke exit 0); invalid UTF-8 returns `Corrupt` cleanly. | Parse `.pli`/workspace sources on the loader thread like meshes; show an error for empty `.pli`. |
| Low | `crates/d3d-cli/src/main.rs:1331-1332, 1490-1491` | Render `width`/`height` and batch `face`/`node`/dimensions are cast `u64 → u32` unvalidated. Verified: `render --width 0 --height 0` exits 1 (`PNG encode error: Zero width not allowed`) instead of exit 2; huge values can OOM/GPU-fail. | Validate dimensions (e.g. `1..=16384`, exit 2) and reject values outside `u32::MAX` before casting. |
| Low | `crates/d3d-core/src/ugrid.rs:416, 424, 470` · `query.rs:81, 89, 130, 147` · `d3d-render/src/tiles.rs:758, 781, 893` | Node/corner/face counts and indices cast to `u32` unchecked; >4.29e9 nodes/corners would wrap silently (not reachable with current grids on practical RAM). `ugrid.rs:384` `n_faces * n_max` is an unchecked multiply. | Use checked conversions / `u64` with a typed `UnsupportedFormat`/limit error. |
| Low | `crates/d3d-app/src/main.rs:89` | Window title is fixed `"d3dview"` (no version, no open file name); no About dialog exists in `crates/d3d-app` (grep found none). M6 acceptance gap. | Set title via `ViewportCommand::Title` (version + active file/workspace) and add an About entry to Help/`?`. |
| Low | `packaging/d3dview.desktop:5-9` | `Exec=d3dview %f` assumes `d3dview` is on `PATH` (tarball installs to `bin/`); `MimeType=application/x-netcdf` only (no `.pli`/`.d3dv.json`), no `TryExec`. Not changed here (packaging owned elsewhere). | Document install/PATH; consider `TryExec`, `X-GNOME-...`/`%F`, MIME entries. |
| Low | `crates/d3d-core/src/logging.rs:39` | `tracing_appender::rolling::never` keeps a single unbounded log file per app; crash logs also accumulate one file per panic. | Use daily/size rotation and cap crash-log count. |

**Checked, no issue found:**

- `crates/d3d-core/src/crs.rs:51`: `&text[i + pat.len()..]` is always on a UTF-8 boundary
  (`find` matches ASCII patterns); `panels.rs:1238-1249` truncates by `.chars()`.
- `pli.rs:39-43, 54-96`: CRLF/LF via `lines()` + `trim()`, 2–3 columns enforced, comments/blanks
  skipped, truncated blocks return `Corrupt`; invalid UTF-8 rejected with `Corrupt` (no panic).
- `ugrid.rs`/`netcdf_probe.rs`/`workspace.rs`: no file-controlled `unwrap`/`expect`/`panic!`;
  unknown/non-NetCDF file → exit 5 (`MissingOrCorrupt`), valid non-UGRID NetCDF → exit 3
  (`MissingMeshTopology`) — both verified with `ncgen` fixture and thesis `gtsm_bob_subset.nc`.
- `crates/d3d-cli/src/main.rs:1190, 1972` and `d3d-render/src/{renderer.rs:853, tiles.rs:534,
  text.rs:113}` expects/guards are internal invariants (not file-controlled).
- `d3d-app/src/app.rs` extension detection is case-insensitive (`.nc`, `.pli`, `.d3dv.json`);
  workspace sources resolve relative to the workspace file dir (`workspace_mgr.rs`).
- `workspace_write`/`save_layout`/`save_workspace` use temp file + rename (fine on Linux).
- Smoke: `D3D_SMOKE_SECS=2 XDG_CONFIG_HOME=/tmp/opencode/t23-cfg ./target/debug/d3dview
  crates/d3d-cli/tests/fixtures/tiny_grid.nc` → exit 0, `smoke: elapsed=2.04s
  offscreen_renders=3 target_resizes=3`, wrote `ui_layout.json`; empty/good `.pli` smoke exit 0.

## Fixed items

None — read-only audit, no source or code changes made.

## Deferred to task122

- Windows path separators / drive / UNC handling, `Path::join` and workspace relative paths;
  lossy `display().to_string()` path strings (also a Linux finding above).
- `std::fs::rename` replacement semantics differ on Windows (workspace/layout atomic saves:
  `workspace_mgr.rs:save_workspace`, `layout.rs:save_layout`, CLI `workspace_write`).
- Unix-specific code: `#[cfg(unix)]` `PermissionsExt` in `d3d-cli` `is_executable`, `.desktop`
  launcher, `rfd` dialog backend behaviour, `/tmp`-style paths in tests only.
- Log/config dirs via `directories::ProjectDirs` (expected to work; unverified on Windows).
- GPU backends (`dx12`/`metal` tokens accepted by `parse_backend`) and release packaging.
