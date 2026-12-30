//! Workspace layer operations + metadata-only snapshots (shared GUI/CLI).
//! A `Workspace` contains only layer metadata/styles/camera — never Mesh or GPU buffers —
//! so cloning it is a cheap undo snapshot.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::types::{D3dError, LayerSpec, SCHEMA_VERSION, Workspace};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceIssue {
    pub kind: String,
    #[serde(default)]
    pub layer: Option<String>,
    pub message: String,
}

impl Workspace {
    pub fn layer(&self, id: &str) -> Option<&LayerSpec> {
        self.layers.iter().find(|l| l.id == id)
    }

    pub fn layer_mut(&mut self, id: &str) -> Option<&mut LayerSpec> {
        self.layers.iter_mut().find(|l| l.id == id)
    }

    /// Appends a layer (topmost z-order). Duplicate ids are rejected.
    pub fn add_layer(&mut self, layer: LayerSpec) -> Result<(), D3dError> {
        if self.layers.iter().any(|l| l.id == layer.id) {
            return Err(D3dError::Validation(format!(
                "layer id `{}` already exists",
                layer.id
            )));
        }
        if layer.id.trim().is_empty() {
            return Err(D3dError::Validation("layer id must not be empty".into()));
        }
        self.layers.push(layer);
        Ok(())
    }

    /// Removes and returns the layer with `id`.
    pub fn remove_layer(&mut self, id: &str) -> Result<LayerSpec, D3dError> {
        let idx = self
            .layers
            .iter()
            .position(|l| l.id == id)
            .ok_or_else(|| D3dError::Validation(format!("layer id `{id}` not found")))?;
        Ok(self.layers.remove(idx))
    }

    /// Moves layer `id` to list index `new_index` (0 = bottom, last = topmost z-order).
    pub fn move_layer(&mut self, id: &str, new_index: usize) -> Result<(), D3dError> {
        let idx = self
            .layers
            .iter()
            .position(|l| l.id == id)
            .ok_or_else(|| D3dError::Validation(format!("layer id `{id}` not found")))?;
        let layer = self.layers.remove(idx);
        let target = new_index.min(self.layers.len());
        self.layers.insert(target, layer);
        Ok(())
    }

    pub fn set_visible(&mut self, id: &str, visible: bool) -> Result<(), D3dError> {
        let l = self
            .layer_mut(id)
            .ok_or_else(|| D3dError::Validation(format!("layer id `{id}` not found")))?;
        l.visible = visible;
        Ok(())
    }

    /// Structural validation (no filesystem IO). Returns all issues found.
    pub fn validate(&self) -> Vec<WorkspaceIssue> {
        let mut issues = Vec::new();
        if self.schema_version != SCHEMA_VERSION {
            issues.push(WorkspaceIssue {
                kind: "schema_version".into(),
                layer: None,
                message: format!(
                    "schema_version {} is not supported (expected {SCHEMA_VERSION})",
                    self.schema_version
                ),
            });
        }
        let mut ids = HashSet::new();
        for l in &self.layers {
            if l.id.trim().is_empty() {
                issues.push(WorkspaceIssue {
                    kind: "empty_id".into(),
                    layer: None,
                    message: "layer has an empty id".into(),
                });
            } else if !ids.insert(l.id.clone()) {
                issues.push(WorkspaceIssue {
                    kind: "duplicate_id".into(),
                    layer: Some(l.id.clone()),
                    message: format!("duplicate layer id `{}`", l.id),
                });
            }
            if l.source.trim().is_empty() {
                issues.push(WorkspaceIssue {
                    kind: "empty_source".into(),
                    layer: Some(l.id.clone()),
                    message: "layer has an empty source path".into(),
                });
            }
            if !(0.0..=1.0).contains(&l.style.opacity) {
                issues.push(WorkspaceIssue {
                    kind: "opacity_out_of_range".into(),
                    layer: Some(l.id.clone()),
                    message: format!("opacity {} is outside 0..=1", l.style.opacity),
                });
            }
            if let Some(c) = &l.style.color
                && crate::color::normalize_hex_color(c).is_none()
            {
                issues.push(WorkspaceIssue {
                    kind: "invalid_color".into(),
                    layer: Some(l.id.clone()),
                    message: format!("invalid color `{c}` (expected hex #RRGGBB)"),
                });
            }
            if !self.view.pixels_per_meter.is_finite() || self.view.pixels_per_meter <= 0.0 {
                issues.push(WorkspaceIssue {
                    kind: "invalid_view".into(),
                    layer: None,
                    message: "view.pixels_per_meter must be a positive finite number".into(),
                });
            }
        }
        issues
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{LayerKind, StyleSpec, Workspace};

    fn layer(id: &str) -> LayerSpec {
        LayerSpec {
            id: id.into(),
            name: id.into(),
            source: "grid.nc".into(),
            kind: LayerKind::MeshFill,
            visible: true,
            style: StyleSpec {
                opacity: 1.0,
                ..Default::default()
            },
            scalar: Some("z".into()),
            time_axis: None,
        }
    }

    #[test]
    fn layer_ops_and_metadata_snapshot() {
        let mut ws = Workspace::default();
        ws.add_layer(layer("a")).unwrap();
        ws.add_layer(layer("b")).unwrap();
        assert!(ws.add_layer(layer("a")).is_err());
        // snapshot is metadata-only (clone is cheap, independent)
        let snap = ws.clone();
        ws.move_layer("a", 1).unwrap();
        assert_eq!(ws.layers[1].id, "a");
        assert_eq!(snap.layers[0].id, "a", "snapshot must not change");
        ws.set_visible("a", false).unwrap();
        assert!(!ws.layer("a").unwrap().visible);
        let removed = ws.remove_layer("a").unwrap();
        assert_eq!(removed.id, "a");
        assert!(ws.remove_layer("a").is_err());
        assert!(ws.validate().is_empty());
    }

    #[test]
    fn validate_reports_issues() {
        let mut l0 = layer("dup");
        l0.source.clear();
        l0.style.opacity = 1.5;
        l0.style.color = Some("not-a-color".into());
        let ws = Workspace {
            schema_version: 99,
            layers: vec![l0, layer("dup")],
            ..Default::default()
        };
        let issues = ws.validate();
        let kinds: Vec<&str> = issues.iter().map(|i| i.kind.as_str()).collect();
        assert!(kinds.contains(&"schema_version"));
        assert!(kinds.contains(&"duplicate_id"));
        assert!(kinds.contains(&"empty_source"));
        assert!(kinds.contains(&"opacity_out_of_range"));
        assert!(kinds.contains(&"invalid_color"));
    }
}
