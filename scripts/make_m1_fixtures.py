#!/usr/bin/env python3
"""Generate M1 reader parity fixtures directly from the .nc files (never from *_grid_stats.json).

Run with:
  PYTHONPATH=/tmp/d3d-py /home/shriar/Projects/dfm-venv/bin/python scripts/make_m1_fixtures.py
"""
from __future__ import annotations

import json
import shutil
import time
from pathlib import Path

import numpy as np
import pyproj
from netCDF4 import Dataset

THESIS = Path("/mnt/Job/Extra/002 - Research - focus/003 - MSc_Thesis")
OUT = Path(__file__).resolve().parents[1] / "crates/d3d-core/tests/fixtures"
OUT.mkdir(parents=True, exist_ok=True)

GRIDS = {
    "test_water": THESIS / "023 - Grid/test_grid_output/test_water_grid_net.nc",
    "whole_bob_v4": THESIS / "013 - Grid_auto_builder/Whole_BoB_v4_grid_output/Whole_BoB_v4_net.nc",
    "whole_bob_v5": THESIS / "013 - Grid_auto_builder/Whole_BoB_v5_grid_output/Whole_BoB_v5_net.nc",
}
PLIS = {
    "whole_bob_v4.pli": THESIS / "013 - Grid_auto_builder/Whole_BoB_v4_grid_output/Whole_BoB_v4.pli",
    "whole_bob_v5.pli": THESIS / "013 - Grid_auto_builder/Whole_BoB_v5_grid_output/Whole_BoB_v5.pli",
}


def attr_map(obj) -> dict[str, str]:
    out = {}
    for k in obj.ncattrs():
        v = obj.getncattr(k)
        if isinstance(v, np.ndarray):
            out[k] = str(v.tolist())
        elif isinstance(v, bytes):
            out[k] = v.decode(errors="replace")
        else:
            out[k] = str(v)
    return out


def container(path: Path) -> str:
    with open(path, "rb") as f:
        magic = f.read(8)
    if magic[:4] == b"CDF\x01":
        return "NETCDF3_CLASSIC"
    if magic[:4] == b"CDF\x02":
        return "NETCDF3_64BIT_OFFSET"
    if magic[:4] == b"CDF\x05":
        return "NETCDF3_64BIT_DATA"
    if magic[:3] == b"\x89HD":
        return "NETCDF4/HDF5"
    return "unknown"


def classify(name, attrs, dim_names, mesh_var, grid_mapping_names):
    looks_crs = any(k in attrs for k in ("crs_wkt", "grid_mapping_name", "epsg", "EPSG_code", "spatial_ref"))
    if name in grid_mapping_names or looks_crs:
        return "grid_mapping"
    if name.endswith("_bnd") or name in ("edge_faces", "face_x", "face_y", "edge_x", "edge_y") or name.endswith(
        ("_edge_faces", "_face_x", "_face_y", "_edge_x", "_edge_y")
    ):
        return "aux"
    if name == mesh_var or (name in dim_names and "cf_role" not in attrs):
        return "index"
    return "data"


def main() -> None:
    geod = pyproj.Geod(ellps="WGS84")
    for key, path in GRIDS.items():
        t0 = time.time()
        ds = Dataset(path, "r")
        print(f"[{key}] {path.name} {container(path)}")

        # discovery (mirrors Rust rules)
        mesh_var = None
        for name, var in ds.variables.items():
            if getattr(var, "cf_role", None) == "mesh_topology":
                mesh_var = name
                break
        if mesh_var is None and "mesh2d" in ds.variables:
            mesh_var = "mesh2d"
        assert mesh_var, key
        mvar = ds.variables[mesh_var]
        coords = getattr(mvar, "node_coordinates", None)
        if coords:
            node_x, node_y = coords.split()[:2]
        else:
            node_x = next(n for n, v in ds.variables.items() if getattr(v, "standard_name", None) == "longitude")
            node_y = next(n for n, v in ds.variables.items() if getattr(v, "standard_name", None) == "latitude")
        face_var_name = getattr(mvar, "face_node_connectivity", f"{mesh_var}_face_nodes")
        edge_var_name = getattr(mvar, "edge_node_connectivity", f"{mesh_var}_edge_nodes")
        if edge_var_name not in ds.variables:
            edge_var_name = None
        z_name = f"{mesh_var}_node_z" if f"{mesh_var}_node_z" in ds.variables else None

        x = np.asarray(ds.variables[node_x][:], dtype=np.float64)
        y = np.asarray(ds.variables[node_y][:], dtype=np.float64)
        n_nodes = x.size

        # faces
        fv = ds.variables[face_var_name]
        fa = attr_map(fv)
        fvals = np.asarray(fv[:], dtype=np.float64)
        f_attrs = attr_map(fv)
        start = int(float(f_attrs.get("start_index", 0)))
        fill = float(f_attrs["_FillValue"]) if "_FillValue" in f_attrs else None
        n_faces, n_max = fvals.shape
        faces = []
        hist = {}
        for row in fvals:
            valid = row[np.isfinite(row)]
            if fill is not None and np.isfinite(fill):
                valid = valid[valid != fill]
            idx = valid.astype(np.int64) - start
            idx = idx[(idx >= 0) & (idx < n_nodes)]
            assert idx.size >= 3
            faces.append(idx)
            hist[str(idx.size)] = hist.get(str(idx.size), 0) + 1

        # edges
        edges = None
        if edge_var_name:
            ev = ds.variables[edge_var_name]
            ea = attr_map(ev)
            evals = np.asarray(ev[:], dtype=np.float64)
            e_start = int(float(ea.get("start_index", 0)))
            e_fill = float(ea["_FillValue"]) if "_FillValue" in ea else None
            ok = np.isfinite(evals).all(axis=1)
            if e_fill is not None and np.isfinite(e_fill):
                ok &= ~(evals == e_fill).any(axis=1)
            e_int = evals[ok].astype(np.int64) - e_start
            e_valid = ((e_int >= 0) & (e_int < n_nodes)).all(axis=1) & (e_int[:, 0] != e_int[:, 1])
            edges = e_int[e_valid]
        n_edges = edges.shape[0] if edges is not None else None

        # z
        z_stats = None
        if z_name:
            zv = ds.variables[z_name]
            za = attr_map(zv)
            z = np.asarray(zv[:], dtype=np.float64)
            zfill = float(za["_FillValue"]) if "_FillValue" in za else None
            valid = np.isfinite(z)
            if zfill is not None and np.isfinite(zfill):
                valid &= z != zfill
            zz = z[valid]
            if zz.size == 0:
                # e.g. Whole_BoB_v5_net.nc: mesh2d_node_z is entirely _FillValue (-999.0)
                z_stats = {"valid": 0, "missing": int((~valid).sum())}
            else:
                z_stats = {
                    "valid": int(zz.size),
                    "min": float(zz.min()),
                    "max": float(zz.max()),
                    "mean": float(zz.mean()),
                    "median": float(np.median(zz)),
                    "missing": int((~valid).sum()),
                }

        # CRS
        gm_name = None
        for n in (node_x, node_y, face_var_name, edge_var_name, z_name):
            if n and n in ds.variables:
                gm = getattr(ds.variables[n], "grid_mapping", None)
                if gm:
                    gm_name = gm.split(":")[0].split()[0]
                    break
        if gm_name is None:
            for n, v in ds.variables.items():
                if n == mesh_var:
                    continue
                a = attr_map(v)
                if any(k in a for k in ("crs_wkt", "grid_mapping_name", "epsg", "EPSG_code", "spatial_ref")):
                    gm_name = n
                    break
        gm_attrs = attr_map(ds.variables[gm_name]) if gm_name and gm_name in ds.variables else {}
        epsg = gm_attrs.get("epsg") or gm_attrs.get("EPSG_code")
        if epsg:
            epsg = int(str(epsg).replace("EPSG:", ""))

        # metrics (geodesic WGS84 via pyproj)
        t1 = time.time()
        if edges is not None:
            lon1, lat1 = x[edges[:, 0]], y[edges[:, 0]]
            lon2, lat2 = x[edges[:, 1]], y[edges[:, 1]]
            _, _, d = geod.inv(lon1, lat1, lon2, lat2)
            d = np.abs(np.asarray(d, dtype=np.float64))
            edge_stats = {
                "min": float(d.min()),
                "mean": float(d.mean()),
                "median": float(np.median(d)),
                "p95": float(np.percentile(d, 95)),
                "max": float(d.max()),
            }
        else:
            edge_stats = None

        # face areas: pyproj loop (geographiclib C); 1M faces can take ~10-20s
        areas = np.empty(len(faces), dtype=np.float64)
        for i, idx in enumerate(faces):
            a, _ = geod.polygon_area_perimeter(x[idx], y[idx])
            areas[i] = abs(a)
        face_area_stats = {
            "sum": float(areas.sum()),
            "min": float(areas.min()),
            "median": float(np.median(areas)),
            "max": float(areas.max()),
        }
        print(f"  metrics in {time.time()-t1:.1f}s")

        # variable classification (mirror Rust inspect_dataset)
        dim_names = set(ds.dimensions.keys())
        grid_mapping_names = set()
        for n in (node_x, node_y, face_var_name, edge_var_name, z_name, mesh_var):
            v = ds.variables.get(n) if n else None
            if v is not None:
                gm = getattr(v, "grid_mapping", None)
                if gm:
                    grid_mapping_names.add(gm.split(":")[0].split()[0])
            a = attr_map(v) if v is not None else {}
            if any(k in a for k in ("crs_wkt", "grid_mapping_name", "epsg", "EPSG_code", "spatial_ref")):
                grid_mapping_names.add(n)
        classes = {}
        for name, var in ds.variables.items():
            classes[name] = classify(name, attr_map(var), dim_names, mesh_var, grid_mapping_names)

        fixture = {
            "file": path.name,
            "container": container(path),
            "n_nodes": int(n_nodes),
            "n_faces": int(n_faces),
            "n_edges": int(n_edges) if n_edges is not None else None,
            "face_size_histogram": hist,
            "z": z_stats,
            "edge_length": edge_stats,
            "face_area": face_area_stats,
            "crs_epsg": epsg,
            "variable_class": classes,
            "node_x": node_x,
            "node_y": node_y,
            "face_nodes": face_var_name,
            "edge_nodes": edge_var_name,
            "node_z": z_name,
        }
        (OUT / f"{key}.json").write_text(json.dumps(fixture, indent=2, sort_keys=True) + "\n")
        ds.close()
        print(f"  done {key} in {time.time()-t0:.1f}s -> {OUT / (key + '.json')}")

    for name, src in PLIS.items():
        shutil.copyfile(src, OUT / name)
        print("copied", name)


if __name__ == "__main__":
    main()
