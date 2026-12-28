#!/usr/bin/env python3
"""Generate synthetic Phase 2 map-file fixtures (NETCDF4 + NETCDF3_CLASSIC) + a station his.nc.

Run with the project venv python (has netCDF4/numpy):
  /home/shriar/Projects/dfm-venv/bin/python scripts/make_phase2_fixtures.py

Outputs (committed fixtures):
  crates/d3d-core/tests/fixtures/phase2/tiny_map.nc       (NETCDF4, 10 timesteps)
  crates/d3d-core/tests/fixtures/phase2/tiny_map_nc3.nc   (NETCDF3_CLASSIC, same data)
  crates/d3d-core/tests/fixtures/phase2/tiny_his.nc       (NETCDF3_CLASSIC station file, no UGRID)
"""
from __future__ import annotations

from pathlib import Path

import numpy as np
from netCDF4 import Dataset

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "crates/d3d-core/tests/fixtures/phase2"
OUT.mkdir(parents=True, exist_ok=True)

# 3x3 node grid (9 nodes, 4 quads, 12 edges), lon/lat WGS84.
xs = np.array([90.0, 90.1, 90.2] * 3, dtype=np.float64)
ys = np.array([22.0, 22.0, 22.0, 22.1, 22.1, 22.1, 22.2, 22.2, 22.2], dtype=np.float64)
faces = np.array([[0, 1, 4, 3], [1, 2, 5, 4], [3, 4, 7, 6], [4, 5, 8, 7]], dtype=np.int32)
edges = np.array(
    [[0, 1], [1, 2], [3, 4], [4, 5], [6, 7], [7, 8],
     [0, 3], [1, 4], [2, 5], [3, 6], [4, 7], [5, 8]],
    dtype=np.int32,
)
nt = 10
times_h = np.arange(nt, dtype=np.float64)
time_bnds = np.stack([times_h - 0.5, times_h + 0.5], axis=1)
node_z = np.array([-10.0, -8.0, -6.0, -8.0, -5.0, -3.0, -6.0, -3.0, -1.0], dtype=np.float64)
face_bl = np.array([-8.0, -5.0, -4.0, -2.0], dtype=np.float64)

# Water level rises with time; face 3 is dry (fill) at step 0, wet afterwards.
s1 = np.empty((nt, 4), dtype=np.float32)
for t in range(nt):
    for f in range(4):
        s1[t, f] = 0.5 + 0.1 * t + 0.15 * f
s1[0, 3] = -9999.0  # dry cell at t=0
s1[1, 3] = -0.05

ucx = np.empty((nt, 12), dtype=np.float32)
for t in range(nt):
    for e in range(12):
        ucx[t, e] = 0.1 + 0.05 * t + 0.01 * e

node_s1 = np.empty((nt, 9), dtype=np.float32)
for t in range(nt):
    for n in range(9):
        node_s1[t, n] = 0.2 + 0.08 * t + 0.03 * n

FILL_F = -9999.0
FILL_I = -999


def add_common(nc: Dataset) -> None:
    nc.Conventions = "CF-1.5 Deltares-0.1 ACDD-1.3"
    nc.title = "d3dview Phase 2 synthetic map fixture"
    nc.source = "d3dview scripts/make_phase2_fixtures.py"
    nc.createDimension("time", None)
    nc.createDimension("nmesh2d_node", 9)
    nc.createDimension("nmesh2d_face", 4)
    nc.createDimension("nmesh2d_edge", 12)
    nc.createDimension("nMaxNodePerFace", 4)
    nc.createDimension("nv", 2)
    nc.createDimension("two", 2)

    mesh = nc.createVariable("mesh2d", "i4")
    mesh.cf_role = "mesh_topology"
    mesh.topology_dimension = np.int32(2)
    mesh.node_coordinates = "mesh2d_node_x mesh2d_node_y"
    mesh.face_node_connectivity = "mesh2d_face_nodes"
    mesh.edge_node_connectivity = "mesh2d_edge_nodes"
    mesh.node_dimension = "nmesh2d_node"
    mesh.face_dimension = "nmesh2d_face"
    mesh.edge_dimension = "nmesh2d_edge"

    crs = nc.createVariable("crs", "i4")
    crs.grid_mapping_name = "latitude_longitude"
    crs.epsg = np.int32(4326)

    nx = nc.createVariable("mesh2d_node_x", "f8", ("nmesh2d_node",))
    nx.units = "degrees_east"
    nx.standard_name = "longitude"
    nx.grid_mapping = "crs"
    nx[:] = xs
    ny = nc.createVariable("mesh2d_node_y", "f8", ("nmesh2d_node",))
    ny.units = "degrees_north"
    ny.standard_name = "latitude"
    ny.grid_mapping = "crs"
    ny[:] = ys

    fn = nc.createVariable(
        "mesh2d_face_nodes", "i4", ("nmesh2d_face", "nMaxNodePerFace"), fill_value=np.int32(FILL_I)
    )
    fn.start_index = np.int32(0)
    fn[:] = faces

    en = nc.createVariable(
        "mesh2d_edge_nodes", "i4", ("nmesh2d_edge", "two"), fill_value=np.int32(FILL_I)
    )
    en.start_index = np.int32(0)
    en[:] = edges

    nz = nc.createVariable("mesh2d_node_z", "f8", ("nmesh2d_node",), fill_value=np.float64(-999.0))
    nz.units = "m"
    nz.long_name = "bathymetry at nodes"
    nz[:] = node_z

    bl = nc.createVariable("mesh2d_flowelem_bl", "f8", ("nmesh2d_face",), fill_value=np.float64(-999.0))
    bl.units = "m"
    bl.long_name = "bathymetry at faces"
    bl[:] = face_bl

    t = nc.createVariable("time", "f8", ("time",))
    t.units = "hours since 2025-07-15 00:00:00"
    t.calendar = "standard"
    t.standard_name = "time"
    t.axis = "T"
    t.bounds = "time_bnds"
    t[:] = times_h

    tb = nc.createVariable("time_bnds", "f8", ("time", "nv"))
    tb[:] = time_bnds

    v = nc.createVariable(
        "mesh2d_s1", "f4", ("time", "nmesh2d_face"), fill_value=np.float32(FILL_F)
    )
    v.units = "m"
    v.long_name = "water level at faces"
    v.standard_name = "sea_surface_height_above_geoid"
    v.location = "face"
    v[:] = s1

    v = nc.createVariable(
        "mesh2d_ucx", "f4", ("time", "nmesh2d_edge"), fill_value=np.float32(FILL_F)
    )
    v.units = "m s-1"
    v.long_name = "x velocity at edges"
    v.location = "edge"
    v[:] = ucx

    v = nc.createVariable(
        "mesh2d_node_s1", "f4", ("time", "nmesh2d_node"), fill_value=np.float32(FILL_F)
    )
    v.units = "m"
    v.long_name = "water level at nodes"
    v.location = "node"
    v[:] = node_s1


def write_map(name: str, fmt: str) -> None:
    p = OUT / name
    with Dataset(p, "w", format=fmt) as nc:
        add_common(nc)
    print("wrote", p)


def write_his() -> None:
    p = OUT / "tiny_his.nc"
    with Dataset(p, "w", format="NETCDF3_CLASSIC") as nc:
        nc.Conventions = "CF-1.5 Deltares-0.1"
        nc.createDimension("time", None)
        nc.createDimension("stations", 2)
        t = nc.createVariable("time", "f8", ("time",))
        t.units = "minutes since 2025-07-15 00:00:00"
        t.calendar = "standard"
        t.standard_name = "time"
        t.axis = "T"
        t[:] = np.arange(nt) * 30.0
        w = nc.createVariable("waterlevel", "f4", ("time", "stations"))
        w.units = "m"
        w.long_name = "observed water level"
        w[:, :] = np.stack([0.5 + 0.1 * np.arange(nt), 0.2 + 0.05 * np.arange(nt)], axis=1)
    print("wrote", p)


def write_utm_grid() -> None:
    """Projected EPSG:32646 (UTM 46N, metres) copy of the static tiny_grid for mixed-CRS tests."""
    src = ROOT / "crates/d3d-cli/tests/fixtures/tiny_grid.nc"
    dst = OUT / "tiny_grid_utm46.nc"

    def lonlat_to_utm46(lon_deg, lat_deg):
        import math
        a = 6378137.0
        f = 1.0 / 298.257223563
        e2 = f * (2.0 - f)
        ep2 = e2 / (1.0 - e2)
        k0 = 0.9996
        lat = math.radians(lat_deg)
        lon = math.radians(lon_deg)
        cm = math.radians(93.0)  # UTM zone 46 central meridian
        sl, cl, tl = math.sin(lat), math.cos(lat), math.tan(lat)
        n = a / math.sqrt(1.0 - e2 * sl * sl)
        t = tl * tl
        c = ep2 * cl * cl
        A = cl * (lon - cm)
        m = a * (
            (1 - e2 / 4 - 3 * e2**2 / 64 - 5 * e2**3 / 256) * lat
            - (3 * e2 / 8 + 3 * e2**2 / 32 + 45 * e2**3 / 1024) * math.sin(2 * lat)
            + (15 * e2**2 / 256 + 45 * e2**3 / 1024) * math.sin(4 * lat)
            - (35 * e2**3 / 3072) * math.sin(6 * lat)
        )
        east = k0 * n * (
            A + (1 - t + c) * A**3 / 6
            + (5 - 18 * t + t * t + 72 * c - 58 * ep2) * A**5 / 120
        ) + 500000.0
        north = k0 * (
            m + n * tl * (
                A * A / 2
                + (5 - t + 9 * c + 4 * c * c) * A**4 / 24
                + (61 - 58 * t + t * t + 600 * c - 330 * ep2) * A**6 / 720
            )
        )
        return east, north

    with Dataset(src) as a:
        xs = a.variables["mesh2d_node_x"][:]
        ys = a.variables["mesh2d_node_y"][:]
        pairs = [lonlat_to_utm46(float(x), float(y)) for x, y in zip(xs, ys)]
        ux = np.array([p[0] for p in pairs])
        uy = np.array([p[1] for p in pairs])
        with Dataset(dst, "w", format="NETCDF4") as b:
            for name, dim in a.dimensions.items():
                b.createDimension(name, None if dim.isunlimited() else len(dim))
            for name, var in a.variables.items():
                fill = var.getncattr("_FillValue") if "_FillValue" in var.ncattrs() else None
                fillv = None if fill is None else fill
                nv = b.createVariable(name, var.datatype, var.dimensions, fill_value=fillv)
                for att in var.ncattrs():
                    if att == "_FillValue":
                        continue
                    setattr(nv, att, var.getncattr(att))
                if name == "mesh2d_node_x":
                    nv.units = "m"
                    if "standard_name" in nv.ncattrs():
                        del nv.standard_name
                    nv.long_name = "UTM 46N easting"
                    nv[:] = np.asarray(ux, dtype=np.float64)
                elif name == "mesh2d_node_y":
                    nv.units = "m"
                    if "standard_name" in nv.ncattrs():
                        del nv.standard_name
                    nv.long_name = "UTM 46N northing"
                    nv[:] = np.asarray(uy, dtype=np.float64)
                elif name == "mesh2d_crs":
                    nv.epsg = np.int32(32646)
                    nv.grid_mapping_name = "transverse_mercator"
                else:
                    nv[:] = var[:]
    print("wrote", dst)


def write_stations() -> None:
    """D-Flow FM style station history fixture (char names, coords, series, static, global)."""
    p = OUT / "tiny_stations.nc"
    names = ["alpha", "bravo", "charlie"]
    xs = [90.0, 90.5, 91.0]
    ys = [22.0, 22.5, 23.0]
    nlen = 16
    nt = 5
    with Dataset(p, "w", format="NETCDF4") as nc:
        nc.Conventions = "CF-1.5 Deltares-0.1"
        nc.createDimension("time", None)
        nc.createDimension("two", 2)
        nc.createDimension("name_len", nlen)
        nc.createDimension("station", len(names))
        t = nc.createVariable("time", "f8", ("time",))
        t.units = "seconds since 2025-07-15 00:00:00 +00:00"
        t.standard_name = "time"
        t.bounds = "time_bds"
        t[:] = np.arange(nt) * 600.0
        tb = nc.createVariable("time_bds", "f8", ("time", "two"))
        tb[:] = np.stack([np.arange(nt) * 600.0 - 300.0, np.arange(nt) * 600.0 + 300.0], axis=1)
        wgs = nc.createVariable("wgs84", "i4")
        wgs.epsg = np.int32(4326)
        wgs.grid_mapping_name = "latitude_longitude"
        from netCDF4 import stringtochar
        sn = nc.createVariable("station_name", "S1", ("station", "name_len"))
        sn[:] = stringtochar(np.array([n.encode("ascii") for n in names], dtype=f"S{nlen}"))
        sx = nc.createVariable("station_x_coordinate", "f8", ("station",), fill_value=np.float64(-999.0))
        sx.units = "degrees_east"
        sx.standard_name = "longitude"
        sx[:] = xs
        sy = nc.createVariable("station_y_coordinate", "f8", ("station",), fill_value=np.float64(-999.0))
        sy.units = "degrees_north"
        sy.standard_name = "latitude"
        sy[:] = ys
        bl = nc.createVariable("bedlevel", "f4", ("station",), fill_value=np.float32(-999.0))
        bl.units = "m"
        bl.long_name = "bottom level"
        bl[:] = np.array([-5.0, -2.0, -4.0], dtype=np.float32)
        wl = nc.createVariable("waterlevel", "f4", ("time", "station"), fill_value=np.float32(-999.0))
        wl.units = "m"
        wl.long_name = "water level"
        wl.coordinates = "station_x_coordinate station_y_coordinate station_name"
        arr = np.empty((nt, 3), dtype=np.float32)
        for ti in range(nt):
            for si in range(3):
                arr[ti, si] = 1.0 + 0.5 * ti + si * 0.1
        arr[2, 1] = -999.0  # dry/fill sample at station bravo, step 2
        wl[:] = arr
        vel = nc.createVariable("velocity", "f4", ("time", "station"), fill_value=np.float32(-999.0))
        vel.units = "m s-1"
        vel.long_name = "velocity magnitude"
        vel[:] = np.arange(nt * 3, dtype=np.float32).reshape(nt, 3) * 0.1
        gv = nc.createVariable("water_balance_total_volume", "f4", ("time",), fill_value=np.float32(-999.0))
        gv.units = "m3"
        gv.long_name = "total volume"
        gv[:] = np.arange(nt, dtype=np.float32) * 100.0
    print("wrote", p)


if __name__ == "__main__":
    write_map("tiny_map.nc", "NETCDF4")
    write_map("tiny_map_nc3.nc", "NETCDF3_CLASSIC")
    write_his()
    write_stations()
    write_utm_grid()
