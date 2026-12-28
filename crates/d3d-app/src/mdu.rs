//! Delft3D-FM `.mdu` / `.ext` and model-folder loader (`task125`).
//!
//! Resolves `NetFile`, `LandBoundaryFile`, `.ext` boundary `locationFile=` / `FILENAME=`,
//! and nearby `.pli` / `.ldb` / `.geojson` overlays relative to the `.mdu` directory
//! (and `input` / parent directories when `PathsRelativeToParent` is set or files live there).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
pub struct ModelBundle {
    #[allow(dead_code)]
    pub mdu_path: Option<PathBuf>,
    pub model_dir: PathBuf,
    pub net_file: Option<PathBuf>,
    pub map_file: Option<PathBuf>,
    pub his_file: Option<PathBuf>,
    pub overlays: Vec<PathBuf>,
    pub missing: Vec<String>,
}

fn strip_comment(line: &str) -> &str {
    // Delft3D INI comments start with `#` (or `*` / `;` in older `.ext` files).
    let s = line.trim();
    if s.starts_with('#') || s.starts_with('*') || s.starts_with(';') {
        return "";
    }
    match s.find('#') {
        Some(idx) => s[..idx].trim(),
        None => s,
    }
}

fn parse_kv(line: &str) -> Option<(String, String)> {
    let clean = strip_comment(line);
    if clean.is_empty() || clean.starts_with('[') {
        return None;
    }
    let (k, v) = clean.split_once('=')?;
    let val = v.trim();
    if val.is_empty() {
        return None;
    }
    Some((k.trim().to_ascii_lowercase(), val.to_string()))
}

fn resolve_candidate(raw: &str, search_dirs: &[PathBuf]) -> Option<PathBuf> {
    let p = Path::new(raw);
    if p.is_absolute() && p.exists() {
        return Some(p.to_path_buf());
    }
    // Handle Windows backslashes inside Linux-opened `.mdu` / `.ext` files.
    let normalized = raw.replace('\\', "/");
    for dir in search_dirs {
        let cand = dir.join(&normalized);
        if cand.exists() {
            return Some(cand);
        }
    }
    None
}

fn is_overlay_ext(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "pli" | "pliz" | "ldb" | "geojson"
    )
}

fn push_unique(list: &mut Vec<PathBuf>, seen: &mut BTreeSet<String>, path: PathBuf) {
    let key = std::fs::canonicalize(&path)
        .unwrap_or_else(|_| path.clone())
        .display()
        .to_string();
    if seen.insert(key) {
        list.push(path);
    }
}

/// Parses a `.ext` file (both new INI format `locationFile=` and legacy `FILENAME=`).
pub fn parse_ext_overlays(ext_path: &Path, search_dirs: &[PathBuf]) -> (Vec<PathBuf>, Vec<String>) {
    let Ok(text) = std::fs::read_to_string(ext_path) else {
        return (Vec::new(), vec![ext_path.display().to_string()]);
    };
    let mut dirs: Vec<PathBuf> = Vec::with_capacity(search_dirs.len() + 1);
    if let Some(parent) = ext_path.parent() {
        dirs.push(parent.to_path_buf());
    }
    dirs.extend_from_slice(search_dirs);

    let mut overlays = Vec::new();
    let mut missing = Vec::new();
    let mut seen = BTreeSet::new();
    for line in text.lines() {
        let Some((k, v)) = parse_kv(line) else {
            continue;
        };
        if (k == "locationfile" || k == "filename")
            && Path::new(&v.replace('\\', "/"))
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| {
                    matches!(
                        e.to_ascii_lowercase().as_str(),
                        "pli" | "pliz" | "ldb" | "geojson"
                    )
                })
        {
            if let Some(resolved) = resolve_candidate(&v, &dirs) {
                push_unique(&mut overlays, &mut seen, resolved);
            } else {
                missing.push(v);
            }
        }
    }
    (overlays, missing)
}

/// Parses a Delft3D-FM `.mdu` file and resolves its grid, optional map output, and overlays.
pub fn parse_mdu(mdu_path: &Path) -> Result<ModelBundle, String> {
    let text = std::fs::read_to_string(mdu_path)
        .map_err(|e| format!("Cannot read {}: {e}", mdu_path.display()))?;
    let model_dir = mdu_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let mut search_dirs = vec![model_dir.clone(), model_dir.join("input")];
    if let Some(parent) = model_dir.parent() {
        search_dirs.push(parent.to_path_buf());
        search_dirs.push(parent.join("input"));
    }

    let mut section = String::new();
    let mut net_raw: Option<String> = None;
    let mut map_raw: Option<String> = None;
    let mut his_raw: Option<String> = None;
    let mut output_dir_raw: Option<String> = None;
    let mut ext_raws: Vec<String> = Vec::new();
    let mut geom_overlays: Vec<String> = Vec::new();

    for line in text.lines() {
        let clean = strip_comment(line);
        if clean.is_empty() {
            continue;
        }
        if clean.starts_with('[') && clean.ends_with(']') {
            section = clean[1..clean.len() - 1].trim().to_ascii_lowercase();
            continue;
        }
        let Some((k, v)) = parse_kv(clean) else {
            continue;
        };
        match (section.as_str(), k.as_str()) {
            ("geometry", "netfile") => net_raw = Some(v),
            ("geometry", "landboundaryfile" | "thindamfile" | "fixedweirfile" | "pillarfile") => {
                for tok in v.split_whitespace() {
                    geom_overlays.push(tok.to_string());
                }
            }
            ("external forcing", "extforcefile" | "extforcefilenew") => {
                for tok in v.split_whitespace() {
                    ext_raws.push(tok.to_string());
                }
            }
            ("output", "outputdir") => output_dir_raw = Some(v),
            ("output", "mapfile") => map_raw = Some(v),
            ("output", "hisfile") => his_raw = Some(v),
            ("output", "crsfile") => geom_overlays.push(v),
            _ => {}
        }
    }

    let mut bundle = ModelBundle {
        mdu_path: Some(mdu_path.to_path_buf()),
        model_dir: model_dir.clone(),
        ..Default::default()
    };

    if let Some(raw) = net_raw {
        if let Some(resolved) = resolve_candidate(&raw, &search_dirs) {
            bundle.net_file = Some(resolved);
        } else {
            bundle.missing.push(raw);
        }
    }
    if bundle.net_file.is_none() {
        bundle.net_file = find_first_matching(&search_dirs, "_net.nc");
    }

    let mut map_dirs = Vec::new();
    if let Some(od) = output_dir_raw {
        map_dirs.push(model_dir.join(od.replace('\\', "/")));
    }
    map_dirs.push(model_dir.join("output"));
    map_dirs.extend_from_slice(&search_dirs);
    if let Some(raw) = map_raw {
        bundle.map_file = resolve_candidate(&raw, &map_dirs);
    }
    if let Some(raw) = his_raw {
        bundle.his_file = resolve_candidate(&raw, &map_dirs);
    } else if bundle.map_file.is_none() {
        bundle.his_file = find_first_matching(&[model_dir.join("output")], "_his.nc");
    }

    let mut seen = BTreeSet::new();
    for raw in geom_overlays {
        if let Some(resolved) = resolve_candidate(&raw, &search_dirs) {
            push_unique(&mut bundle.overlays, &mut seen, resolved);
        } else {
            bundle.missing.push(raw);
        }
    }
    for raw in ext_raws {
        if let Some(ext_path) = resolve_candidate(&raw, &search_dirs) {
            let (ov, miss) = parse_ext_overlays(&ext_path, &search_dirs);
            for p in ov {
                push_unique(&mut bundle.overlays, &mut seen, p);
            }
            bundle.missing.extend(miss);
        } else {
            bundle.missing.push(raw);
        }
    }

    // Auto-add sibling overlays in the model dir and input dir (deduplicated).
    for dir in [model_dir.clone(), model_dir.join("input")] {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            entries.sort();
            for p in entries {
                if p.is_file() && is_overlay_ext(&p) {
                    push_unique(&mut bundle.overlays, &mut seen, p);
                }
            }
        }
    }

    Ok(bundle)
}

/// Discovers a Delft3D-FM model inside a directory (prefers `*.mdu`, falls back to `*_net.nc`
/// plus any `.pli` / `.ldb` / `.geojson` overlays).
pub fn discover_model_folder(dir: &Path) -> Result<ModelBundle, String> {
    if !dir.is_dir() {
        return Err(format!("Not a directory: {}", dir.display()));
    }
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("Cannot read folder {}: {e}", dir.display()))?
        .flatten()
        .map(|e| e.path())
        .collect();
    entries.sort();

    if let Some(mdu) = entries.iter().find(|p| {
        p.is_file()
            && p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("mdu"))
    }) {
        return parse_mdu(mdu);
    }

    let search_dirs = vec![dir.to_path_buf(), dir.join("input")];
    let net_file = find_first_matching(&search_dirs, "_net.nc");
    let map_file = find_first_matching(&[dir.join("output"), dir.to_path_buf()], "_map.nc");
    let his_file = find_first_matching(&[dir.join("output"), dir.to_path_buf()], "_his.nc");
    let mut overlays = Vec::new();
    let mut seen = BTreeSet::new();
    for d in &search_dirs {
        if let Ok(rd) = std::fs::read_dir(d) {
            let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            files.sort();
            for p in files {
                if p.is_file() && is_overlay_ext(&p) {
                    push_unique(&mut overlays, &mut seen, p);
                }
            }
        }
    }
    if net_file.is_none() && map_file.is_none() && his_file.is_none() && overlays.is_empty() {
        return Err(format!(
            "No .mdu, *_net.nc, *_map.nc, *_his.nc, or overlay files found in {}",
            dir.display()
        ));
    }
    Ok(ModelBundle {
        mdu_path: None,
        model_dir: dir.to_path_buf(),
        net_file,
        map_file,
        his_file,
        overlays,
        missing: Vec::new(),
    })
}

fn find_first_matching(dirs: &[PathBuf], suffix: &str) -> Option<PathBuf> {
    let lower_suffix = suffix.to_ascii_lowercase();
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(d) else {
            continue;
        };
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        files.sort();
        for p in files {
            if p.is_file()
                && p.file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|n| n.to_ascii_lowercase().ends_with(&lower_suffix))
            {
                return Some(p);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_tmp(tag: &str) -> PathBuf {
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let d = std::env::temp_dir().join(format!("d3d-mdu-test-{tag}-{ns}"));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn parses_mdu_ext_and_resolves_relative_files() {
        let dir = make_tmp("basic");
        std::fs::create_dir_all(dir.join("input")).unwrap();
        std::fs::write(dir.join("grid_net.nc"), b"").unwrap();
        std::fs::write(dir.join("coast.ldb"), b"").unwrap();
        std::fs::write(dir.join("input/bnd.pli"), b"").unwrap();
        std::fs::write(dir.join("extra.geojson"), b"{}").unwrap();
        std::fs::write(
            dir.join("FlowFM_bnd.ext"),
            "[General]\nfileVersion=2.02\n[Boundary]\nquantity=waterlevelbnd\nlocationFile=bnd.pli\nlocationFile=missing.pli\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("FlowFM.mdu"),
            "# comment\r\n[geometry]\r\nNetFile = grid_net.nc # grid\r\nLandBoundaryFile = coast.ldb\r\n[external forcing]\r\nExtForceFileNew = FlowFM_bnd.ext\r\n",
        )
        .unwrap();

        let b = discover_model_folder(&dir).unwrap();
        assert_eq!(
            b.net_file.as_ref().and_then(|p| p.file_name()),
            Some("grid_net.nc".as_ref())
        );
        let names: Vec<String> = b
            .overlays
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        assert!(names.contains(&"coast.ldb".to_string()));
        assert!(names.contains(&"bnd.pli".to_string()));
        assert!(names.contains(&"extra.geojson".to_string()));
        assert_eq!(b.missing, vec!["missing.pli".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn falls_back_to_net_nc_when_netfile_blank() {
        let dir = make_tmp("fallback");
        std::fs::write(dir.join("model_net.nc"), b"").unwrap();
        std::fs::write(dir.join("FlowFM.mdu"), "[geometry]\nNetFile =\n").unwrap();
        let b = parse_mdu(&dir.join("FlowFM.mdu")).unwrap();
        assert_eq!(
            b.net_file.as_ref().and_then(|p| p.file_name()),
            Some("model_net.nc".as_ref())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
