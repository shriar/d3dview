#!/usr/bin/env bash
# Dependency guard: d3d-render and d3d-cli must never pull GUI crates.
set -euo pipefail
cd "$(dirname "$0")/.."

# GUI toolkits/display clients are forbidden. Note: `wgpu-hal` unavoidably pulls
# raw-window-handle + wayland-sys as internal transitive crates; those two are allowed.
forbidden='^(egui|egui[-_].*|eframe|winit|rfd|smithay-client-toolkit.*|wayland-client|wayland-backend|wayland-scanner|wayland-protocols|xcb.*|x11.*|gtk.*|gdk.*|glib.*|gio.*|glutin.*|ashpd|zbus)( |$)'

for pkg in d3d-render d3d-cli; do
    deps="$(cargo tree -p "$pkg" -e normal,build --prefix none --no-dedupe | awk '{print $1}' | sort -u)"
    if echo "$deps" | grep -Eq "$forbidden"; then
        echo "ERROR: $pkg depends on a forbidden GUI crate:" >&2
        echo "$deps" | grep -E "$forbidden" >&2
        exit 1
    fi
    echo "OK: $pkg has zero GUI dependencies"
done
