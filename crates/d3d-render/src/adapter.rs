//! Headless adapter discovery / selection (no surface is ever created here).

use serde::{Deserialize, Serialize};

use crate::RenderError;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AdapterReport {
    pub name: String,
    pub vendor: u32,
    pub device: u32,
    pub backend: String,
    pub device_type: String,
    pub driver: String,
    pub driver_info: String,
}

pub fn adapter_report(adapter: &wgpu::Adapter) -> AdapterReport {
    let info = adapter.get_info();
    AdapterReport {
        name: info.name,
        vendor: info.vendor,
        device: info.device,
        backend: format!("{:?}", info.backend),
        device_type: format!("{:?}", info.device_type),
        driver: info.driver,
        driver_info: info.driver_info,
    }
}

/// Parses a backend string or comma-separated list (e.g. `vulkan,gl` or `cpu`).
/// Returns the enabled wgpu backends and whether CPU/software adapters are required (`--backend cpu`).
pub fn parse_backend(backend: Option<&str>) -> Result<(wgpu::Backends, bool), RenderError> {
    let raw = match backend {
        Some(s) => s.to_string(),
        None => match std::env::var("WGPU_BACKEND") {
            Ok(v) => v,
            Err(_) => "auto".to_string(),
        },
    };
    let mut backends = wgpu::Backends::empty();
    let mut prefer_cpu = false;
    for token in raw.split(',').map(|t| t.trim().to_ascii_lowercase()) {
        if token.is_empty() {
            continue;
        }
        match token.as_str() {
            "auto" => backends |= wgpu::Backends::VULKAN | wgpu::Backends::GL,
            "vulkan" => backends |= wgpu::Backends::VULKAN,
            "gl" | "opengl" => backends |= wgpu::Backends::GL,
            "dx12" => backends |= wgpu::Backends::DX12,
            "metal" => backends |= wgpu::Backends::METAL,
            "webgpu" => backends |= wgpu::Backends::BROWSER_WEBGPU,
            "cpu" | "software" => {
                backends |= wgpu::Backends::VULKAN | wgpu::Backends::GL;
                prefer_cpu = true;
            }
            other => {
                return Err(RenderError::NoAdapter(format!(
                    "unknown backend `{other}` (expected auto|vulkan|gl|dx12|cpu, comma-separated allowed)"
                )));
            }
        }
    }
    if backends.is_empty() {
        return Err(RenderError::NoAdapter(format!(
            "no backend selected in `{raw}`"
        )));
    }
    Ok((backends, prefer_cpu))
}

#[derive(Debug, Clone, Default)]
pub struct AdapterOptions {
    pub backend: Option<String>,
    pub adapter: Option<String>,
    pub prefer_cpu: bool,
}

fn devicetype_rank(dt: wgpu::DeviceType, prefer_cpu: bool) -> u8 {
    use wgpu::DeviceType::*;
    if prefer_cpu {
        match dt {
            Cpu => 0,
            _ => 1,
        }
    } else {
        match dt {
            DiscreteGpu => 0,
            IntegratedGpu => 1,
            VirtualGpu => 2,
            Cpu => 3,
            Other => 4,
        }
    }
}

pub fn list_adapters(instance: &wgpu::Instance, backends: wgpu::Backends) -> Vec<wgpu::Adapter> {
    pollster::block_on(instance.enumerate_adapters(backends))
}

/// Picks an adapter from an explicit list. Numeric `hint` selects by index,
/// otherwise a case-insensitive name substring is used. When `prefer_cpu` is set only
/// `DeviceType::Cpu` adapters are accepted (never silently falls back to a hardware GPU).
pub fn pick_adapter_from(
    adapters: &[wgpu::Adapter],
    hint: Option<&str>,
    prefer_cpu: bool,
    surface: Option<&wgpu::Surface<'_>>,
) -> Result<wgpu::Adapter, String> {
    let compatible: Vec<&wgpu::Adapter> = adapters
        .iter()
        .filter(|a| surface.is_none_or(|s| a.is_surface_supported(s)))
        .filter(|a| !prefer_cpu || a.get_info().device_type == wgpu::DeviceType::Cpu)
        .collect();
    if compatible.is_empty() {
        return Err(format!(
            "no{} suitable adapter among {} enumerated{}",
            if prefer_cpu { " CPU/software" } else { "" },
            adapters.len(),
            if adapters.is_empty() {
                " (is a Vulkan/GL driver installed?)"
            } else {
                ""
            }
        ));
    }
    if let Some(hint) = hint {
        if let Ok(idx) = hint.parse::<usize>() {
            return compatible.get(idx).map(|a| (*a).clone()).ok_or_else(|| {
                format!(
                    "adapter index {idx} out of range (have {})",
                    compatible.len()
                )
            });
        }
        let hint_l = hint.to_ascii_lowercase();
        return compatible
            .iter()
            .find(|a| a.get_info().name.to_ascii_lowercase().contains(&hint_l))
            .map(|a| (*a).clone())
            .ok_or_else(|| {
                format!(
                    "adapter matching `{hint}` not found; available: {}",
                    compatible
                        .iter()
                        .map(|a| format!("{} [{:?}]", a.get_info().name, a.get_info().backend))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            });
    }
    compatible
        .iter()
        .min_by_key(|a| devicetype_rank(a.get_info().device_type, prefer_cpu))
        .map(|a| (*a).clone())
        .ok_or_else(|| "no suitable adapter".to_string())
}

/// Selects an adapter from explicitly enumerated adapters (no surface involved).
pub fn select_adapter(
    instance: &wgpu::Instance,
    backends: wgpu::Backends,
    adapter_hint: Option<&str>,
    prefer_cpu: bool,
) -> Result<wgpu::Adapter, RenderError> {
    let adapters = list_adapters(instance, backends);
    match pick_adapter_from(&adapters, adapter_hint, prefer_cpu, None) {
        Ok(a) => Ok(a),
        Err(msg) => {
            if prefer_cpu && adapter_hint.is_none() {
                // Try wgpu's fallback-adapter path, but only without an explicit --adapter hint
                // and only if the returned adapter really is a CPU/software adapter.
                let a =
                    pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                        power_preference: wgpu::PowerPreference::LowPower,
                        force_fallback_adapter: true,
                        compatible_surface: None,
                        ..Default::default()
                    }))
                    .map_err(|e| {
                        RenderError::NoAdapter(format!("{msg}; fallback request failed: {e}"))
                    })?;
                if a.get_info().device_type != wgpu::DeviceType::Cpu {
                    return Err(RenderError::NoAdapter(format!(
                        "{msg}; fallback adapter `{}` is not a CPU/software adapter",
                        a.get_info().name
                    )));
                }
                return Ok(a);
            }
            Err(RenderError::NoAdapter(msg))
        }
    }
}

pub struct GpuContext {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub report: AdapterReport,
}

impl GpuContext {
    pub fn new(opts: &AdapterOptions) -> Result<Self, RenderError> {
        let (backends, env_cpu) = parse_backend(opts.backend.as_deref())?;
        let prefer_cpu = opts.prefer_cpu || env_cpu;
        let adapter_hint = opts
            .adapter
            .clone()
            .or_else(|| std::env::var("D3D_ADAPTER").ok());
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = select_adapter(&instance, backends, adapter_hint.as_deref(), prefer_cpu)?;
        let report = adapter_report(&adapter);
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("d3d-device"),
            required_features: wgpu::Features::empty(),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .map_err(|e| RenderError::Request(e.to_string()))?;
        Ok(Self {
            instance,
            adapter,
            device,
            queue,
            report,
        })
    }
}

/// Enumerates every adapter for the selected backends (headless; no surface).
pub fn describe_adapters(opts: &AdapterOptions) -> Result<Vec<AdapterReport>, RenderError> {
    let (backends, _) = parse_backend(opts.backend.as_deref())?;
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    Ok(list_adapters(&instance, backends)
        .iter()
        .map(adapter_report)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_parsing() {
        let (b, cpu) = parse_backend(Some("vulkan")).unwrap();
        assert!(b.contains(wgpu::Backends::VULKAN) && !cpu);
        let (_, cpu) = parse_backend(Some("cpu")).unwrap();
        assert!(cpu);
        let (b, cpu) = parse_backend(Some("vulkan,gl")).unwrap();
        assert!(b.contains(wgpu::Backends::VULKAN) && b.contains(wgpu::Backends::GL) && !cpu);
        assert!(parse_backend(Some("bogus")).is_err());
    }
}
