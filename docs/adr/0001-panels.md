# ADR 0001 — Fixed collapsible panels (no docking crates)

- Status: accepted (user-locked decision, Phase 1)
- Date: 2026-12-28

## Decision

The GUI uses egui's built-in `egui::Panel` API (the 0.38 successor of
`SidePanel` / `TopBottomPanel`) as **fixed, resizable, collapsible panels with
tabs inside them**:

- Left: Layers + Variables tabs
- Right: Inspector + Statistics tabs
- Bottom: Log (closed by default; never auto-pops; toasts carry a "View log" action)
- Top toolbar, bottom status bar, central canvas hosting the offscreen wgpu texture

Hide/show via `×`, View menu, `L` (Layers), `P` (Properties), `Tab` (canvas-only).
"Reset layout" restores defaults.

**No `egui_dock` / `egui_tiles` dependency. No drag-and-drop docking.**

## Rationale

- User locked fixed collapsible side panels for Phase 1.
- Zero extra dependency / pre-alpha API risk; fewer surprises across egui releases.
- Predictable panel geometry keeps canvas resize behaviour simple: the offscreen
  target is reallocated only when the canvas physical pixel size actually changes.

## M0 sanity check (≤ 2 h spike)

Implemented in `crates/d3d-app/src/main.rs` (M0 canvas spike):

- `egui::Panel::top` toolbar, `Panel::left` (resizable, default 280 px) and
  `Panel::right` (resizable) panels, `Panel::bottom` status bar, central canvas.
- `L` / `P` toggle the side panels; toggling resizes the canvas and recreates the
  preallocated MSAA target only on that real size change (never mid-frame).
- Collapsing header inside the left panel; resizable splitters work.
- Verified on egui 0.38.1: this version exposes the unified fixed-panel API as
  `egui::Panel::left/right/top/bottom(...).resizable(true).show(ui, ...)` (the
  SidePanel/TopBottomPanel concept; those old names are no longer re-exported in 0.38).
- Wayland smoke test (`D3D_SMOKE_SECS=3 ./target/debug/d3dview`) ran successfully on
  NVIDIA GTX 1650 [Vulkan] (default) and Intel UHD 630 [Vulkan] (`D3D_ADAPTER=Intel`);
  screenshot confirmed toolbar, left/right panels, status bar and central offscreen canvas.
- Canvas resize / panel toggles recreate both preallocated MSAA targets only on a real
  canvas pixel-size change; MSAA toggle switches the registered texture view with no reallocation.
- `cargo tree` for `d3d-app` contains no `egui_dock`/`egui_tiles`; `cargo tree` guard for
  `d3d-render`/`d3d-cli` confirms zero GUI toolkits.

Result: accept fixed collapsible panels; no docking crates added.
