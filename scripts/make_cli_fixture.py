#!/usr/bin/env python3
"""Generate a tiny 2x2-quad UGRID NetCDF fixture for CLI/CI headless tests."""
from pathlib import Path
import numpy as np
from netCDF4 import Dataset

out = Path(__file__).resolve().parents[1] / "crates/d3d-cli/tests/fixtures/tiny_grid.nc"
out.parent.mkdir(parents=True, exist_ok=True)
ds = Dataset(out, "w", format="NETCDF4")
ds.Conventions = "CF-1.9 UGRID-1.0"
ds.title = "d3d-cli tiny test grid (2x2 quads, 9 nodes)"
ds.createDimension("mesh2d_nNodes", 9)
ds.createDimension("mesh2d_nFaces", 4)
ds.createDimension("mesh2d_nMax_face_nodes", 4)
ds.createDimension("mesh2d_nEdges", 12)
ds.createDimension("two", 2)

lon, lat = np.meshgrid([90.0, 90.2, 90.4], [22.0, 22.2, 22.4])
# node order: row-major south->north (lat ascending)
x = np.array([90.0, 90.2, 90.4, 90.0, 90.2, 90.4, 90.0, 90.2, 90.4])
y = np.array([22.0, 22.0, 22.0, 22.2, 22.2, 22.2, 22.4, 22.4, 22.4])
z = np.array([-1.0, -1.5, -2.0, -2.5, -3.0, -3.5, -4.0, -4.5, -5.0])

vx = ds.createVariable("mesh2d_node_x", "f8", ("mesh2d_nNodes",))
vx.standard_name = "longitude"; vx.units = "degrees_east"; vx.grid_mapping = "mesh2d_crs"
vx[:] = x
vy = ds.createVariable("mesh2d_node_y", "f8", ("mesh2d_nNodes",))
vy.standard_name = "latitude"; vy.units = "degrees_north"; vy.grid_mapping = "mesh2d_crs"
vy[:] = y
vz = ds.createVariable("mesh2d_node_z", "f8", ("mesh2d_nNodes",), fill_value=np.float64(-999.0))
vz.units = "m"; vz.grid_mapping = "mesh2d_crs"
vz[:] = z

# 4 quads (1-based, CCW): cells [0,1],[1,2],[2,3],[3,4] in row-major nodes 1..9
faces = np.array([
    [1, 2, 5, 4],
    [2, 3, 6, 5],
    [4, 5, 8, 7],
    [5, 6, 9, 8],
], dtype=np.int32)
vf = ds.createVariable("mesh2d_face_nodes", "i4", ("mesh2d_nFaces", "mesh2d_nMax_face_nodes"), fill_value=np.int32(-999))
vf.cf_role = "face_node_connectivity"; vf.start_index = np.int32(1)
vf[:] = faces

# 12 unique edges (1-based), horizontal rows + vertical columns
edges = []
for r in range(3):
    for c in range(2):
        a = r * 3 + c + 1
        edges.append([a, a + 1])
for r in range(2):
    for c in range(3):
        a = r * 3 + c + 1
        edges.append([a, a + 3])
ve = ds.createVariable("mesh2d_edge_nodes", "i4", ("mesh2d_nEdges", "two"), fill_value=np.int32(-999))
ve.cf_role = "edge_node_connectivity"; ve.start_index = np.int32(1)
ve[:] = np.array(edges, dtype=np.int32)

vc = ds.createVariable("mesh2d_crs", "i4", ())
vc.epsg = np.int32(4326); vc.grid_mapping_name = "latitude_longitude"
vc[:] = 0

vm = ds.createVariable("mesh2d", "i4", ())
vm.cf_role = "mesh_topology"
vm.node_coordinates = "mesh2d_node_x mesh2d_node_y"
vm.face_node_connectivity = "mesh2d_face_nodes"
vm.edge_node_connectivity = "mesh2d_edge_nodes"
vm[:] = 0
ds.close()
print("wrote", out, out.stat().st_size, "bytes")
