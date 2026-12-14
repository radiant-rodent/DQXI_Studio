#!/usr/bin/env python3
"""Generic glTF / GLB monster model & animation importer for DQXI Studio (B1).

Imports a rigged glTF/GLB onto a DQXI monster family:
- Battle model (<family><variant>_h.bch) + motion (<family>_btl/motion_btl.bch):
  appends source bones after the donor skeleton (`src_*`) plus `FocusPoint`,
  supports 2-bone smooth skinning (splitting meshes cleanly at the 20-bone
  PICA200 limit), and resamples mapped battle clips onto `src_*` bones.
- Field model (<family><variant>_l.bch) + motion (<family>_fld/motion_fld.bch):
  keeps the exact donor skeleton (bone count, names, `mesh` node bones),
  configures donor joints `bones[2..first_mesh]` as carriers with exact
  parent-relative transforms, remaps skin weights to those carriers, and
  writes field clips in place (`inplace: true`, rotation + translation only,
  no scale channels) with `field.bxon` staged when missing.

Usage:
    python -m tools.monster_import inspect-source path/to/model.glb
    python -m tools.monster_import inspect-family m160 --variant a
    python -m tools.monster_import import --spec spec.json
"""
from __future__ import annotations

import argparse
import base64
import json
import math
import re
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from tools.field_anim_map import parse_field_bxon_clips  # noqa: E402
from tools.pack import Pack  # noqa: E402
from tools.patch_asset import rebuild_pack  # noqa: E402

BCHBUILD = ROOT / "tools" / "bch_build" / "bin" / "Release" / "net9.0" / "BchBuild.exe"
ROMFS_3D = ROOT / "game_data" / "romfs" / "3d"
PACKS_3D = ROOT / "game_data" / "packs" / "3d"

_COMP_FORMATS = {
    5120: ("b", 1),
    5121: ("B", 1),
    5122: ("h", 2),
    5123: ("H", 2),
    5125: ("I", 4),
    5126: ("f", 4),
}
_TYPE_COUNTS = {
    "SCALAR": 1,
    "VEC2": 2,
    "VEC3": 3,
    "VEC4": 4,
    "MAT4": 16,
}


# ---------------------------------------------------------------------------
# Math helpers (glTF right-handed Y-up -> SPICA Scale * Rx * Ry * Rz * Trans)
# ---------------------------------------------------------------------------
def _quat_to_mat3(q: list[float] | tuple[float, ...]) -> np.ndarray:
    x, y, z, w = float(q[0]), float(q[1]), float(q[2]), float(q[3])
    n = math.sqrt(x * x + y * y + z * z + w * w) or 1.0
    x, y, z, w = x / n, y / n, z / n, w / n
    xx, yy, zz = x * x, y * y, z * z
    xy, xz, yz = x * y, x * z, y * z
    wx, wy, wz = w * x, w * y, w * z
    return np.array(
        [
            [1.0 - 2.0 * (yy + zz), 2.0 * (xy - wz), 2.0 * (xz + wy)],
            [2.0 * (xy + wz), 1.0 - 2.0 * (xx + zz), 2.0 * (yz - wx)],
            [2.0 * (xz - wy), 2.0 * (yz + wx), 1.0 - 2.0 * (xx + yy)],
        ],
        dtype=np.float64,
    )


def _mat3_to_euler_xyz(R: np.ndarray) -> list[float]:
    """Extract (rx, ry, rz) matching column-vector R = Rz(rz) @ Ry(ry) @ Rx(rx)
    (which equals row-vector System.Numerics CreateRotationX(rx)*CreateRotationY(ry)*CreateRotationZ(rz)).
    """
    sy = max(-1.0, min(1.0, float(-R[2, 0])))
    ry = math.asin(sy)
    cy = math.cos(ry)
    if abs(cy) > 1e-6:
        rx = math.atan2(float(R[2, 1]), float(R[2, 2]))
        rz = math.atan2(float(R[1, 0]), float(R[0, 0]))
    else:
        rx = math.atan2(float(-R[1, 2]), float(R[1, 1]))
        rz = 0.0
    return [rx, ry, rz]


def _trs_to_mat4(t, q, s) -> np.ndarray:
    M = np.eye(4, dtype=np.float64)
    R = _quat_to_mat3(q)
    M[:3, :3] = R * np.array(s, dtype=np.float64)[None, :]
    M[:3, 3] = np.array(t, dtype=np.float64)
    return M


def _mat4_to_trs(M: np.ndarray) -> tuple[list[float], list[float], list[float]]:
    t = [float(M[0, 3]), float(M[1, 3]), float(M[2, 3])]
    A = M[:3, :3]
    sx = float(np.linalg.norm(A[:, 0]))
    sy = float(np.linalg.norm(A[:, 1]))
    sz = float(np.linalg.norm(A[:, 2]))
    if np.linalg.det(A) < 0:
        sx = -sx
    R = np.zeros((3, 3), dtype=np.float64)
    R[:, 0] = A[:, 0] / (sx if abs(sx) > 1e-9 else 1.0)
    R[:, 1] = A[:, 1] / (sy if abs(sy) > 1e-9 else 1.0)
    R[:, 2] = A[:, 2] / (sz if abs(sz) > 1e-9 else 1.0)
    r = _mat3_to_euler_xyz(R)
    return t, r, [sx, sy, sz]


def _slerp(q0: list[float], q1: list[float], u: float) -> list[float]:
    a = np.array(q0, dtype=np.float64)
    b = np.array(q1, dtype=np.float64)
    a /= np.linalg.norm(a) or 1.0
    b /= np.linalg.norm(b) or 1.0
    dot = float(np.dot(a, b))
    if dot < 0.0:
        b = -b
        dot = -dot
    if dot > 0.9995:
        res = a + u * (b - a)
        res /= np.linalg.norm(res) or 1.0
        return res.tolist()
    theta0 = math.acos(min(1.0, max(-1.0, dot)))
    sin0 = math.sin(theta0)
    theta = theta0 * u
    s0 = math.cos(theta) - dot * math.sin(theta) / sin0
    s1 = math.sin(theta) / sin0
    res = s0 * a + s1 * b
    res /= np.linalg.norm(res) or 1.0
    return res.tolist()


def _unwrap_angle(prev: float, cur: float) -> float:
    d = cur - prev
    while d > math.pi:
        cur -= 2.0 * math.pi
        d = cur - prev
    while d < -math.pi:
        cur += 2.0 * math.pi
        d = cur - prev
    return cur


# ---------------------------------------------------------------------------
# glTF / GLB loader
# ---------------------------------------------------------------------------
def _load_gltf_container(path: Path) -> tuple[dict, list[bytes]]:
    raw = path.read_bytes()
    if raw[:4] == b"glTF":
        version, length = struct.unpack_from("<II", raw, 4)
        if version != 2:
            raise ValueError(f"unsupported GLB version {version}")
        off = 12
        gltf = None
        bin_chunk = b""
        while off + 8 <= min(length, len(raw)):
            clen, ctype = struct.unpack_from("<II", raw, off)
            off += 8
            cdata = raw[off : off + clen]
            off += clen
            if ctype == 0x4E4F534A:  # JSON
                gltf = json.loads(cdata.decode("utf-8"))
            elif ctype == 0x004E4942:  # BIN
                bin_chunk = cdata
        if gltf is None:
            raise ValueError("GLB has no JSON chunk")
        buffers = []
        for i, buf in enumerate(gltf.get("buffers", [])):
            uri = buf.get("uri")
            if uri is None and i == 0:
                buffers.append(bin_chunk)
            elif uri:
                buffers.append(_resolve_uri(path.parent, uri))
            else:
                buffers.append(b"")
        return gltf, buffers

    gltf = json.loads(raw.decode("utf-8"))
    buffers = []
    for buf in gltf.get("buffers", []):
        uri = buf.get("uri")
        buffers.append(_resolve_uri(path.parent, uri) if uri else b"")
    return gltf, buffers


def _resolve_uri(base_dir: Path, uri: str) -> bytes:
    if uri.startswith("data:"):
        _, b64 = uri.split(",", 1)
        return base64.b64decode(b64)
    return (base_dir / uri).read_bytes()


def _read_accessor(gltf: dict, buffers: list[bytes], idx: int) -> np.ndarray:
    acc = gltf["accessors"][idx]
    count = int(acc["count"])
    comp_type = int(acc["componentType"])
    fmt, csize = _COMP_FORMATS[comp_type]
    ncomp = _TYPE_COUNTS[acc["type"]]
    norm = bool(acc.get("normalized", False))

    if "bufferView" in acc:
        bv = gltf["bufferViews"][acc["bufferView"]]
        buf = buffers[bv["buffer"]]
        boff = int(bv.get("byteOffset", 0)) + int(acc.get("byteOffset", 0))
        stride = int(bv.get("byteStride", 0)) or (ncomp * csize)
        arr = np.zeros((count, ncomp), dtype=np.float64 if comp_type == 5126 or norm else np.int64)
        efmt = "<" + fmt * ncomp
        if comp_type == 5126:
            for i in range(count):
                arr[i] = struct.unpack_from(efmt, buf, boff + i * stride)
        else:
            for i in range(count):
                vals = struct.unpack_from(efmt, buf, boff + i * stride)
                if norm:
                    if comp_type == 5121:
                        arr[i] = [v / 255.0 for v in vals]
                    elif comp_type == 5123:
                        arr[i] = [v / 65535.0 for v in vals]
                    elif comp_type == 5120:
                        arr[i] = [max(-1.0, v / 127.0) for v in vals]
                    elif comp_type == 5122:
                        arr[i] = [max(-1.0, v / 32767.0) for v in vals]
                else:
                    arr[i] = vals
    else:
        arr = np.zeros((count, ncomp), dtype=np.float64)

    if "sparse" in acc:
        sp = acc["sparse"]
        scount = int(sp["count"])
        iv = sp["indices"]
        ibv = gltf["bufferViews"][iv["bufferView"]]
        ibuf = buffers[ibv["buffer"]]
        ioff = int(ibv.get("byteOffset", 0)) + int(iv.get("byteOffset", 0))
        ifmt, isize = _COMP_FORMATS[int(iv["componentType"])]
        vv = sp["values"]
        vbv = gltf["bufferViews"][vv["bufferView"]]
        vbuf = buffers[vbv["buffer"]]
        voff = int(vbv.get("byteOffset", 0)) + int(vv.get("byteOffset", 0))
        vfmt = "<" + fmt * ncomp
        vstride = int(vbv.get("byteStride", 0)) or (ncomp * csize)
        for k in range(scount):
            si = struct.unpack_from("<" + ifmt, ibuf, ioff + k * isize)[0]
            arr[si] = struct.unpack_from(vfmt, vbuf, voff + k * vstride)

    if acc["type"] == "MAT4":
        # glTF stores column-major MAT4; reshape with transpose to row-major (count, 4, 4)
        return arr.reshape((count, 4, 4)).transpose(0, 2, 1)
    if ncomp == 1:
        return arr.reshape((count,))
    return arr


def _node_local_mat(node: dict) -> np.ndarray:
    if "matrix" in node:
        return np.array(node["matrix"], dtype=np.float64).reshape((4, 4)).T
    t = node.get("translation", [0.0, 0.0, 0.0])
    q = node.get("rotation", [0.0, 0.0, 0.0, 1.0])
    s = node.get("scale", [1.0, 1.0, 1.0])
    return _trs_to_mat4(t, q, s)


def _load_image_rgba(gltf: dict, buffers: list[bytes], base_dir: Path, img_idx: int) -> Image.Image:
    import io

    img_def = gltf["images"][img_idx]
    if "bufferView" in img_def:
        bv = gltf["bufferViews"][img_def["bufferView"]]
        buf = buffers[bv["buffer"]]
        boff = int(bv.get("byteOffset", 0))
        blen = int(bv["byteLength"])
        raw = buf[boff : boff + blen]
    elif "uri" in img_def:
        raw = _resolve_uri(base_dir, img_def["uri"])
    else:
        return Image.new("RGBA", (8, 8), (200, 200, 200, 255))
    im = Image.open(io.BytesIO(raw)).convert("RGBA")
    return im


def _fit_3ds_texture(im: Image.Image) -> Image.Image:
    """Ensure power-of-2 dimensions in [8, 256] for 3DS PICA200 VRAM."""
    def pow2_dim(v: int) -> int:
        p = 8
        while p < v and p < 256:
            p *= 2
        return min(256, p)

    w, h = im.size
    nw, nh = pow2_dim(w), pow2_dim(h)
    if (w, h) != (nw, nh):
        resample = Image.Resampling.NEAREST if (w <= 64 and h <= 64) else Image.Resampling.BILINEAR
        im = im.resize((nw, nh), resample)
    return im


def _sanitize_bone_names(raw_names: list[str]) -> list[str]:
    used: set[str] = set()
    out: list[str] = []
    for i, raw in enumerate(raw_names):
        clean = re.sub(r"[^A-Za-z0-9_]+", "_", raw.strip()).strip("_") or f"bone_{i}"
        cand = f"src_{clean}"
        if len(cand) > 48:
            cand = cand[:48]
        base = cand
        n = 2
        while cand in used:
            cand = f"{base[:42]}_{n}"
            n += 1
        used.add(cand)
        out.append(cand)
    return out


class LoadedSource:
    def __init__(self, path: Path):
        self.path = path
        self.gltf, self.buffers = _load_gltf_container(path)
        self.nodes = self.gltf.get("nodes", [])
        self.node_parent: dict[int, int] = {}
        for pi, n in enumerate(self.nodes):
            for ci in n.get("children", []):
                self.node_parent[ci] = pi
        self.node_world = self._compute_node_worlds()

        skins = self.gltf.get("skins", [])
        self.skinned = len(skins) > 0 and len(skins[0].get("joints", [])) > 0
        self.joints: list[dict] = []
        self.joint_node_to_idx: dict[int, int] = {}
        self.joint_ibms: list[np.ndarray] = []

        if self.skinned:
            skin = skins[0]
            joint_nodes: list[int] = list(skin["joints"])
            joint_set = set(joint_nodes)
            for ji, ni in enumerate(joint_nodes):
                self.joint_node_to_idx[ni] = ji
            if "inverseBindMatrices" in skin:
                ibms = _read_accessor(self.gltf, self.buffers, skin["inverseBindMatrices"])
                self.joint_ibms = [ibms[ji] for ji in range(len(joint_nodes))]
            else:
                self.joint_ibms = [np.linalg.inv(self.node_world[ni]) for ni in joint_nodes]

            raw_names = [self.nodes[ni].get("name") or f"joint_{ji}" for ji, ni in enumerate(joint_nodes)]
            safe_names = _sanitize_bone_names(raw_names)
            for ji, ni in enumerate(joint_nodes):
                pnode = self.node_parent.get(ni)
                parent_ji = self.joint_node_to_idx[pnode] if pnode in joint_set else -1
                if parent_ji < 0 and pnode is not None:
                    anc_world = self.node_world[pnode]
                    local_m = anc_world @ _node_local_mat(self.nodes[ni])
                else:
                    anc_world = np.eye(4, dtype=np.float64)
                    local_m = _node_local_mat(self.nodes[ni])
                t, r, s = _mat4_to_trs(local_m)
                self.joints.append(
                    {
                        "index": ji,
                        "node": ni,
                        "name": raw_names[ji],
                        "dq_name": safe_names[ji],
                        "parent": parent_ji,
                        "anc_world": anc_world,
                        "local_mat": local_m,
                        "world_mat": self.node_world[ni],
                        "t": t,
                        "r": r,
                        "s": s,
                        "vertex_count": 0,
                    }
                )
        else:
            # Unskinned glTF: make one joint per mesh-bearing node (or single root)
            mesh_nodes = [i for i, n in enumerate(self.nodes) if "mesh" in n]
            if not mesh_nodes:
                mesh_nodes = [0] if self.nodes else []
            if not mesh_nodes:
                self.joints.append(
                    {
                        "index": 0,
                        "node": -1,
                        "name": "root",
                        "dq_name": "src_root",
                        "parent": -1,
                        "anc_world": np.eye(4, dtype=np.float64),
                        "local_mat": np.eye(4, dtype=np.float64),
                        "world_mat": np.eye(4, dtype=np.float64),
                        "t": [0.0, 0.0, 0.0],
                        "r": [0.0, 0.0, 0.0],
                        "s": [1.0, 1.0, 1.0],
                        "vertex_count": 0,
                    }
                )
            else:
                mesh_set = set(mesh_nodes)
                for ji, ni in enumerate(mesh_nodes):
                    self.joint_node_to_idx[ni] = ji
                raw_names = [self.nodes[ni].get("name") or f"part_{ji}" for ji, ni in enumerate(mesh_nodes)]
                safe_names = _sanitize_bone_names(raw_names)
                for ji, ni in enumerate(mesh_nodes):
                    pnode = self.node_parent.get(ni)
                    parent_ji = self.joint_node_to_idx[pnode] if pnode in mesh_set else -1
                    if parent_ji < 0 and pnode is not None:
                        anc_world = self.node_world[pnode]
                        local_m = anc_world @ _node_local_mat(self.nodes[ni])
                    else:
                        anc_world = np.eye(4, dtype=np.float64)
                        local_m = _node_local_mat(self.nodes[ni])
                    t, r, s = _mat4_to_trs(local_m)
                    self.joints.append(
                        {
                            "index": ji,
                            "node": ni,
                            "name": raw_names[ji],
                            "dq_name": safe_names[ji],
                            "parent": parent_ji,
                            "anc_world": anc_world,
                            "local_mat": local_m,
                            "world_mat": self.node_world[ni],
                            "t": t,
                            "r": r,
                            "s": s,
                            "vertex_count": 0,
                        }
                    )

        self.meshes, self.materials = self._load_meshes()
        self.clips = self._load_clips()

    def _compute_node_worlds(self) -> list[np.ndarray]:
        n = len(self.nodes)
        worlds: list[np.ndarray | None] = [None] * n

        def get_w(i: int) -> np.ndarray:
            if worlds[i] is not None:
                return worlds[i]  # type: ignore[return-value]
            lm = _node_local_mat(self.nodes[i])
            p = self.node_parent.get(i)
            w = (get_w(p) @ lm) if p is not None else lm
            worlds[i] = w
            return w

        for i in range(n):
            get_w(i)
        return worlds  # type: ignore[return-value]

    def _load_meshes(self) -> tuple[list[dict], list[dict]]:
        gltf_mats = self.gltf.get("materials", [])
        gltf_texs = self.gltf.get("textures", [])
        materials: list[dict] = []
        for mi, gm in enumerate(gltf_mats):
            pbr = gm.get("pbrMetallicRoughness", {})
            bcf = pbr.get("baseColorFactor", [1.0, 1.0, 1.0, 1.0])
            bct = pbr.get("baseColorTexture")
            img = None
            if bct is not None and "index" in bct:
                ti = int(bct["index"])
                if ti < len(gltf_texs) and "source" in gltf_texs[ti]:
                    img = _load_image_rgba(self.gltf, self.buffers, self.path.parent, int(gltf_texs[ti]["source"]))
            if img is None:
                rgba = tuple(max(0, min(255, int(round(c * 255)))) for c in bcf[:4])
                img = Image.new("RGBA", (8, 8), rgba)
            img = _fit_3ds_texture(img)
            alpha_mode = gm.get("alphaMode", "OPAQUE")
            alpha_test = int(round(float(gm.get("alphaCutoff", 0.5)) * 255)) if alpha_mode == "MASK" else None
            cull = "none" if gm.get("doubleSided", False) else "back"
            materials.append(
                {
                    "index": mi,
                    "name": re.sub(r"[^A-Za-z0-9_]+", "_", gm.get("name") or f"mat_{mi}").strip("_") or f"mat_{mi}",
                    "image": img,
                    "alpha_test": alpha_test,
                    "cull": cull,
                }
            )
        if not materials:
            materials.append(
                {
                    "index": 0,
                    "name": "default_mat",
                    "image": Image.new("RGBA", (8, 8), (210, 210, 210, 255)),
                    "alpha_test": None,
                    "cull": "back",
                }
            )

        out_meshes: list[dict] = []
        mesh_nodes = [i for i, n in enumerate(self.nodes) if "mesh" in n]
        if not mesh_nodes and self.gltf.get("meshes"):
            mesh_nodes = [-1]

        bind_mats = None
        if self.skinned:
            bind_mats = [self.joints[ji]["world_mat"] @ self.joint_ibms[ji] for ji in range(len(self.joints))]

        for ni in mesh_nodes:
            if ni >= 0:
                m_idx = int(self.nodes[ni]["mesh"])
                m_world = self.node_world[ni]
            else:
                m_idx = 0
                m_world = np.eye(4, dtype=np.float64)
            gm = self.gltf["meshes"][m_idx]
            mname = gm.get("name") or (self.nodes[ni].get("name") if ni >= 0 else None) or f"mesh_{m_idx}"
            for pi, prim in enumerate(gm.get("primitives", [])):
                mode = int(prim.get("mode", 4))
                if mode not in (4, 5, 6):
                    continue
                attrs = prim.get("attributes", {})
                if "POSITION" not in attrs:
                    continue
                pos = _read_accessor(self.gltf, self.buffers, int(attrs["POSITION"]))
                nvert = len(pos)
                norms = _read_accessor(self.gltf, self.buffers, int(attrs["NORMAL"])) if "NORMAL" in attrs else None
                uvs = _read_accessor(self.gltf, self.buffers, int(attrs["TEXCOORD_0"])) if "TEXCOORD_0" in attrs else None
                cols = _read_accessor(self.gltf, self.buffers, int(attrs["COLOR_0"])) if "COLOR_0" in attrs else None

                if self.skinned and "JOINTS_0" in attrs and "WEIGHTS_0" in attrs:
                    j0 = _read_accessor(self.gltf, self.buffers, int(attrs["JOINTS_0"]))
                    w0 = _read_accessor(self.gltf, self.buffers, int(attrs["WEIGHTS_0"]))
                else:
                    fallback_j = self.joint_node_to_idx.get(ni, 0) if not self.skinned else 0
                    j0 = np.full((nvert, 4), fallback_j, dtype=np.int64)
                    w0 = np.zeros((nvert, 4), dtype=np.float64)
                    w0[:, 0] = 1.0

                if "indices" in prim:
                    raw_idx = _read_accessor(self.gltf, self.buffers, int(prim["indices"])).astype(np.int64).tolist()
                else:
                    raw_idx = list(range(nvert))
                tris = self._triangulate(raw_idx, mode)
                if not tris:
                    continue

                # Compute per-vertex bind position, normal, color, uv, top-2 bones
                verts: list[dict] = []
                for vi in range(nvert):
                    js = [int(j0[vi, k]) for k in range(4)]
                    ws = [float(w0[vi, k]) for k in range(4)]
                    pairs = [(j, w) for j, w in zip(js, ws) if 0 <= j < len(self.joints) and w > 1e-6]
                    pairs.sort(key=lambda x: -x[1])
                    if not pairs:
                        pairs = [(0, 1.0)]
                    if len(pairs) == 1:
                        b0, b1 = pairs[0][0], pairs[0][0]
                        wb0, wb1 = 1.0, 0.0
                    else:
                        b0, raw_w0 = pairs[0]
                        b1, raw_w1 = pairs[1]
                        tot = raw_w0 + raw_w1
                        pct0 = max(1, min(99, int(round((raw_w0 / tot) * 100)))) if b0 != b1 else 100
                        pct1 = 100 - pct0
                        wb0, wb1 = pct0 / 100.0, pct1 / 100.0
                        if pct1 == 0:
                            b1 = b0
                    self.joints[b0]["vertex_count"] += 1

                    p_local = np.array([pos[vi, 0], pos[vi, 1], pos[vi, 2], 1.0], dtype=np.float64)
                    if bind_mats is not None and "JOINTS_0" in attrs:
                        M_bind = wb0 * bind_mats[b0] + wb1 * bind_mats[b1]
                    else:
                        M_bind = m_world
                    p_w = (M_bind @ p_local)[:3]

                    if norms is not None:
                        n_local = np.array([norms[vi, 0], norms[vi, 1], norms[vi, 2]], dtype=np.float64)
                        R_bind = M_bind[:3, :3]
                        try:
                            n_w = np.linalg.inv(R_bind).T @ n_local
                        except np.linalg.LinAlgError:
                            n_w = R_bind @ n_local
                        nlen = float(np.linalg.norm(n_w))
                        n_w = (n_w / nlen) if nlen > 1e-8 else np.array([0.0, 1.0, 0.0])
                    else:
                        n_w = np.array([0.0, 1.0, 0.0])

                    u_val = float(uvs[vi, 0]) if uvs is not None else 0.0
                    v_val = float(uvs[vi, 1]) if uvs is not None else 0.0
                    if cols is not None:
                        c = cols[vi]
                        col = [float(c[0]), float(c[1]), float(c[2]), float(c[3]) if len(c) > 3 else 1.0]
                    else:
                        col = [1.0, 1.0, 1.0, 1.0]

                    verts.append(
                        {
                            "p": [float(p_w[0]), float(p_w[1]), float(p_w[2])],
                            "uv": [u_val, v_val],
                            "n": [float(n_w[0]), float(n_w[1]), float(n_w[2])],
                            "c": col,
                            "b0": b0,
                            "w0": wb0,
                            "b1": b1,
                            "w1": wb1,
                        }
                    )

                if norms is None:
                    self._compute_vertex_normals(verts, tris)

                mat_idx = int(prim.get("material", 0))
                if mat_idx >= len(materials):
                    mat_idx = 0
                out_meshes.append(
                    {
                        "name": f"{mname}_{pi}" if len(gm.get("primitives", [])) > 1 else mname,
                        "material": mat_idx,
                        "verts": verts,
                        "tris": tris,
                    }
                )
        return out_meshes, materials

    @staticmethod
    def _triangulate(raw: list[int], mode: int) -> list[int]:
        if mode == 4:
            return raw[: (len(raw) // 3) * 3]
        tris: list[int] = []
        if mode == 5:  # TRIANGLE_STRIP
            for i in range(len(raw) - 2):
                a, b, c = raw[i], raw[i + 1], raw[i + 2]
                if i % 2 == 1:
                    b, c = c, b
                if len({a, b, c}) == 3:
                    tris.extend((a, b, c))
        elif mode == 6:  # TRIANGLE_FAN
            for i in range(1, len(raw) - 1):
                tris.extend((raw[0], raw[i], raw[i + 1]))
        return tris

    @staticmethod
    def _compute_vertex_normals(verts: list[dict], tris: list[int]) -> None:
        acc = np.zeros((len(verts), 3), dtype=np.float64)
        for i in range(0, len(tris), 3):
            ia, ib, ic = tris[i], tris[i + 1], tris[i + 2]
            pa = np.array(verts[ia]["p"])
            pb = np.array(verts[ib]["p"])
            pc = np.array(verts[ic]["p"])
            fn = np.cross(pb - pa, pc - pa)
            acc[ia] += fn
            acc[ib] += fn
            acc[ic] += fn
        for i, v in enumerate(verts):
            ln = float(np.linalg.norm(acc[i]))
            n = (acc[i] / ln) if ln > 1e-8 else np.array([0.0, 1.0, 0.0])
            v["n"] = [float(n[0]), float(n[1]), float(n[2])]

    def _load_clips(self) -> list[dict]:
        clips: list[dict] = []
        for ai, anim in enumerate(self.gltf.get("animations", [])):
            name = anim.get("name") or f"clip_{ai}"
            samplers = anim.get("samplers", [])
            channels = anim.get("channels", [])
            node_tracks: dict[int, dict[str, tuple[str, np.ndarray, np.ndarray]]] = {}
            max_t = 0.0
            for ch in channels:
                tgt = ch.get("target", {})
                node_idx = tgt.get("node")
                path = tgt.get("path")
                if node_idx is None or path not in ("translation", "rotation", "scale"):
                    continue
                smp = samplers[ch["sampler"]]
                times = _read_accessor(self.gltf, self.buffers, int(smp["input"])).astype(np.float64)
                vals = _read_accessor(self.gltf, self.buffers, int(smp["output"])).astype(np.float64)
                interp = smp.get("interpolation", "LINEAR")
                if len(times) > 0:
                    max_t = max(max_t, float(times[-1]))
                node_tracks.setdefault(int(node_idx), {})[path] = (interp, times, vals)
            frames = max(1, int(round(max_t * 30.0)))
            clips.append(
                {
                    "name": name,
                    "duration": max_t,
                    "frames": frames,
                    "tracks": node_tracks,
                }
            )
        return clips

    def bounds(self) -> dict[str, float]:
        xs, ys, zs = [], [], []
        for m in self.meshes:
            for v in m["verts"]:
                p = v["p"]
                xs.append(p[0])
                ys.append(p[1])
                zs.append(p[2])
        if not xs:
            return {"width": 0.0, "height": 0.0}
        w = max(max(xs) - min(xs), max(zs) - min(zs))
        h = max(ys) - min(ys)
        return {"width": round(float(w), 3), "height": round(float(h), 3)}

    def sample_clip_world(self, clip: dict, u: float, scale: float) -> list[np.ndarray]:
        """Compute world 4x4 matrix of every joint at normalized clip time u in [0, 1]."""
        sec = u * clip["duration"]
        tracks = clip["tracks"]
        worlds: list[np.ndarray | None] = [None] * len(self.joints)

        def eval_track(track, default, is_quat: bool):
            interp, times, vals = track
            if len(times) == 0:
                return default
            if interp == "CUBICSPLINE":
                # CUBICSPLINE packs [inTangent, value, outTangent] per keyframe
                vals_v = vals[1::3]
            else:
                vals_v = vals
            if sec <= times[0] or len(times) == 1:
                return vals_v[0].tolist()
            if sec >= times[-1]:
                return vals_v[-1].tolist()
            hi = int(np.searchsorted(times, sec, side="right"))
            lo = max(0, hi - 1)
            hi = min(len(times) - 1, hi)
            if interp == "STEP" or times[hi] <= times[lo]:
                return vals_v[lo].tolist()
            alpha = float((sec - times[lo]) / (times[hi] - times[lo]))
            if is_quat:
                return _slerp(vals_v[lo].tolist(), vals_v[hi].tolist(), alpha)
            return ((1.0 - alpha) * vals_v[lo] + alpha * vals_v[hi]).tolist()

        def joint_local(j: dict) -> np.ndarray:
            ni = j["node"]
            if ni < 0 or ni not in tracks:
                M = j["local_mat"].copy()
                M[:3, 3] *= scale
                return M
            nd = self.nodes[ni]
            nt = tracks[ni]
            dt = nd.get("translation", [0.0, 0.0, 0.0])
            dq = nd.get("rotation", [0.0, 0.0, 0.0, 1.0])
            ds = nd.get("scale", [1.0, 1.0, 1.0])
            t = eval_track(nt["translation"], dt, False) if "translation" in nt else dt
            q = eval_track(nt["rotation"], dq, True) if "rotation" in nt else dq
            s = eval_track(nt["scale"], ds, False) if "scale" in nt else ds
            M = _trs_to_mat4(t, q, s)
            if j["parent"] < 0:
                M = j["anc_world"] @ M
            M[:3, 3] *= scale
            return M

        def get_w(ji: int) -> np.ndarray:
            if worlds[ji] is not None:
                return worlds[ji]  # type: ignore[return-value]
            j = self.joints[ji]
            lm = joint_local(j)
            w = (get_w(j["parent"]) @ lm) if j["parent"] >= 0 else lm
            worlds[ji] = w
            return w

        for ji in range(len(self.joints)):
            get_w(ji)
        return worlds  # type: ignore[return-value]


# ---------------------------------------------------------------------------
# Donor inspection helpers (packs + romfs fallback)
# ---------------------------------------------------------------------------
def _extract_member(pack_rel: str, unpacked_rel: str, member: str) -> bytes | None:
    unpacked = PACKS_3D / unpacked_rel
    if unpacked.is_file():
        return unpacked.read_bytes()
    pk_path = ROMFS_3D / pack_rel
    if not pk_path.is_file():
        return None
    pk = Pack.parse(pk_path.read_bytes())
    return next((e.data for e in pk.entries if e.name == member), None)


def _run_mcbuild_info(bch_bytes: bytes) -> list[str]:
    with tempfile.TemporaryDirectory() as td:
        fp = Path(td) / "model.bch"
        fp.write_bytes(bch_bytes)
        res = subprocess.run([str(BCHBUILD), "info", str(fp), "x"], capture_output=True, text=True)
    if res.returncode != 0:
        raise RuntimeError(f"BchBuild info failed: {(res.stderr or res.stdout).strip()}")
    return res.stdout.splitlines()


def _parse_donor_bch(bch_bytes: bytes) -> dict:
    info = _run_mcbuild_info(bch_bytes)
    mats = [(ln.split()[1], "-ss-" in ln) for ln in info if ln.strip().startswith("mat ")]
    meshes = [
        (int(ln.split()[1]), int(ln.split(" mat ")[1].split()[0]))
        for ln in info
        if ln.strip().startswith("mesh ") and " skin Smooth " in ln and "BoneIndex:" in ln
    ]
    if not meshes:
        raise ValueError("donor BCH has no smooth-skinned mesh")
    mi, mat_idx = next(((i, m) for i, m in meshes if not mats[m][1]), meshes[0])

    vec = r"<([^>]*)>"
    bones: list[dict] = []
    for ln in info:
        m = re.match(r"\s+bone (\d+) (\S+) parent (-?\d+) t " + vec + " r " + vec + " s " + vec, ln)
        if m:
            f = lambda g: [float(v) for v in g.split(",")]
            bones.append(
                {
                    "name": m.group(2),
                    "parent": int(m.group(3)),
                    "t": f(m.group(4)),
                    "r": f(m.group(5)),
                    "s": f(m.group(6)),
                }
            )
    return {
        "bone_count": len(bones),
        "bones": bones,
        "template_mat": mats[mat_idx][0],
        "template_mesh": mi,
        "has_focus_point": any(b["name"] == "FocusPoint" for b in bones),
    }


def _clips_of_bch(bch_bytes: bytes) -> list[dict]:
    with tempfile.TemporaryDirectory() as td:
        fp = Path(td) / "motion.bch"
        fp.write_bytes(bch_bytes)
        res = subprocess.run([str(BCHBUILD), "clipdump", str(fp)], capture_output=True, text=True)
    if res.returncode != 0:
        raise RuntimeError(f"BchBuild clipdump failed: {(res.stderr or res.stdout).strip()}")
    out: list[dict] = []
    for ln in res.stdout.splitlines():
        if " frames " in ln and not ln.startswith(" "):
            name, rest = ln.split(" frames ", 1)
            out.append(
                {
                    "name": name.strip(),
                    "frames": int(rest.split()[0]),
                    "loop": "IsLooping" in ln,
                }
            )
    return out


def _clip_action_map(bxon_bytes: bytes | None) -> dict[str, list[str]]:
    if not bxon_bytes:
        return {}
    by_clip: dict[str, list[str]] = {}
    for action, clips in parse_field_bxon_clips(bxon_bytes):
        for c in clips:
            if action and action not in by_clip.setdefault(c, []):
                by_clip[c].append(action)
    return by_clip


def inspect_source(source_path: Path) -> dict:
    src = LoadedSource(source_path)
    return {
        "source": str(source_path),
        "bones": [
            {
                "index": j["index"],
                "name": j["name"],
                "parent": j["parent"],
                "vertex_count": j["vertex_count"],
            }
            for j in src.joints
        ],
        "clips": [
            {
                "name": c["name"],
                "duration": round(float(c["duration"]), 4),
                "frames": int(c["frames"]),
            }
            for c in src.clips
        ],
        "meshes": [
            {
                "name": m["name"],
                "triangles": len(m["tris"]) // 3,
                "vertices": len(m["verts"]),
            }
            for m in src.meshes
        ],
        "bounds": src.bounds(),
    }


def inspect_family(family: str, variant: str = "a", btl_from: str | None = None) -> dict:
    btl_fam = btl_from or family
    h_bytes = _extract_member(f"model/{family}{variant}_h.pack", f"model/{family}{variant}_h/{family}{variant}_h.bch", f"{family}{variant}_h.bch")
    l_bytes = _extract_member(f"model/{family}{variant}_l.pack", f"model/{family}{variant}_l/{family}{variant}_l.bch", f"{family}{variant}_l.bch")
    btl_bytes = _extract_member(f"motion/{btl_fam}_btl.pack", f"motion/{btl_fam}_btl/motion_btl.bch", "motion_btl.bch")
    fld_bytes = _extract_member(f"motion/{family}_fld.pack", f"motion/{family}_fld/motion_fld.bch", "motion_fld.bch")

    btl_bxon = _extract_member(f"motion/{btl_fam}_btl.pack", f"motion/{btl_fam}_btl/battle.bxon", "battle.bxon")
    fld_bxon = _extract_member(f"motion/{family}_fld.pack", f"motion/{family}_fld/field.bxon", "field.bxon")
    has_field_bxon = fld_bxon is not None
    if fld_bxon is None:
        fld_bxon = _extract_member("motion/m161_fld.pack", "motion/m161_fld/field.bxon", "field.bxon")

    btl_actions = _clip_action_map(btl_bxon)
    fld_actions = _clip_action_map(fld_bxon)

    donor_h = _parse_donor_bch(h_bytes) if h_bytes else None
    donor_l = _parse_donor_bch(l_bytes) if l_bytes else None

    field_carriers: list[str] = []
    if donor_l:
        bones = donor_l["bones"]
        first_mesh = next((i for i, b in enumerate(bones) if b["name"] == "mesh"), len(bones))
        field_carriers = [b["name"] for b in bones[2:first_mesh]]

    btl_clips = _clips_of_bch(btl_bytes) if btl_bytes else []
    for c in btl_clips:
        c["actions"] = btl_actions.get(c["name"], [])

    fld_clips = _clips_of_bch(fld_bytes) if fld_bytes else []
    for c in fld_clips:
        c["actions"] = fld_actions.get(c["name"], [])

    return {
        "family": family,
        "variant": variant,
        "btl_from": btl_fam,
        "has_model_h": h_bytes is not None,
        "has_model_l": l_bytes is not None,
        "has_btl_pack": btl_bytes is not None,
        "has_fld_pack": fld_bytes is not None,
        "has_field_bxon": has_field_bxon,
        "field_carriers": field_carriers,
        "battle_clips": btl_clips,
        "field_clips": fld_clips,
        "donor_has_focus_point": bool(donor_h and donor_h["has_focus_point"]),
    }


# ---------------------------------------------------------------------------
# Mesh splitting (<= 20 bones per mesh for PICA200)
# ---------------------------------------------------------------------------
def _split_mesh_for_palette(verts: list[dict], tris: list[int], bone_resolver) -> list[tuple[list[list], list[int]]]:
    """Build BchBuild vertex arrays and triangle indices, splitting into chunks with <= 20 bones each."""
    # Pre-resolve per-vertex (b0, w0, b1, w1) -> integer bone ids
    resolved = [bone_resolver(v) for v in verts]

    batches: list[list[int]] = []
    cur_tris: list[int] = []
    cur_bones: set[int] = set()
    for t in range(0, len(tris), 3):
        ia, ib, ic = tris[t], tris[t + 1], tris[t + 2]
        tb = {resolved[ia][0], resolved[ia][2], resolved[ib][0], resolved[ib][2], resolved[ic][0], resolved[ic][2]}
        if len(cur_bones | tb) > 20 and cur_tris:
            batches.append(cur_tris)
            cur_tris = []
            cur_bones = set()
        cur_tris.extend((ia, ib, ic))
        cur_bones |= tb
    if cur_tris:
        batches.append(cur_tris)

    out: list[tuple[list[list], list[int]]] = []
    for batch_tris in batches:
        remap: dict[int, int] = {}
        b_verts: list[list] = []
        b_tris: list[int] = []
        for vi in batch_tris:
            ni = remap.get(vi)
            if ni is None:
                ni = len(b_verts)
                remap[vi] = ni
                v = verts[vi]
                b0, w0, b1, w1 = resolved[vi]
                px, py, pz = v["p"]
                u, tv = v["uv"]
                nx, ny, nz = v["n"]
                r, g, b, a = v["c"]
                b_verts.append(
                    [
                        round(px, 5),
                        round(py, 5),
                        round(pz, 5),
                        round(u, 5),
                        round(1.0 - tv, 5),
                        round(nx, 5),
                        round(ny, 5),
                        round(nz, 5),
                        r,
                        g,
                        b,
                        a,
                        b0,
                        round(w0, 4),
                        b1,
                        round(w1, 4),
                    ]
                )
            b_tris.append(ni)
        out.append((b_verts, b_tris))
    return out


# ---------------------------------------------------------------------------
# Import pipeline
# ---------------------------------------------------------------------------
def _scale_verts(verts: list[dict], scale: float) -> list[dict]:
    if abs(scale - 1.0) < 1e-7:
        return verts
    out = []
    for v in verts:
        nv = dict(v)
        nv["p"] = [v["p"][0] * scale, v["p"][1] * scale, v["p"][2] * scale]
        out.append(nv)
    return out


def _write_preview_obj(src: LoadedSource, scaled_meshes: list[dict], tex_paths: list[Path], work_dir: Path) -> Path:
    obj_path = work_dir / "preview.obj"
    mtl_path = work_dir / "preview.mtl"

    mtl_lines = []
    for mi, mat in enumerate(src.materials):
        mtl_lines.append(f"newmtl {mat['name']}")
        mtl_lines.append("Ka 0.2 0.2 0.2")
        mtl_lines.append("Kd 1.0 1.0 1.0")
        mtl_lines.append(f"map_Kd {tex_paths[mi].name}")
        mtl_lines.append("")
    mtl_path.write_text("\n".join(mtl_lines), encoding="utf-8")

    obj_lines = [f"mtllib {mtl_path.name}"]
    v_off = 1
    for m in scaled_meshes:
        obj_lines.append(f"g {m['name']}")
        obj_lines.append(f"usemtl {src.materials[m['material']]['name']}")
        for v in m["verts"]:
            p, uv, n = v["p"], v["uv"], v["n"]
            obj_lines.append(f"v {p[0]:.6f} {p[1]:.6f} {p[2]:.6f}")
            obj_lines.append(f"vt {uv[0]:.6f} {1.0 - uv[1]:.6f}")
            obj_lines.append(f"vn {n[0]:.6f} {n[1]:.6f} {n[2]:.6f}")
        tris = m["tris"]
        for i in range(0, len(tris), 3):
            a, b, c = tris[i] + v_off, tris[i + 1] + v_off, tris[i + 2] + v_off
            obj_lines.append(f"f {a}/{a}/{a} {b}/{b}/{b} {c}/{c}/{c}")
        v_off += len(m["verts"])
    obj_path.write_text("\n".join(obj_lines), encoding="utf-8")
    return obj_path


def _sample_battle_clip(src: LoadedSource, clip: dict, dq_frames: int, scale: float) -> dict[str, dict[str, list]]:
    step = 2 if dq_frames > 2 else 1
    samples = sorted(set(list(range(0, dq_frames, step)) + [dq_frames]))
    curves: dict[str, dict[str, list]] = {}
    prev_euler: dict[int, list[float]] = {}

    for f in samples:
        u = (f / dq_frames) if dq_frames > 0 else 0.0
        worlds = src.sample_clip_world(clip, u, scale)
        for ji, j in enumerate(src.joints):
            p = j["parent"]
            if p >= 0:
                local_m = np.linalg.inv(worlds[p]) @ worlds[ji]
            else:
                local_m = worlds[ji]
            t, r, s = _mat4_to_trs(local_m)
            if ji in prev_euler:
                r = [_unwrap_angle(prev_euler[ji][k], r[k]) for k in range(3)]
            prev_euler[ji] = r
            bname = j["dq_name"]
            c = curves.setdefault(bname, {})
            for ch, val in zip(("tx", "ty", "tz"), t):
                c.setdefault(ch, []).append([f, round(val, 5)])
            for ch, val in zip(("rx", "ry", "rz"), r):
                c.setdefault(ch, []).append([f, round(val, 5)])
            for ch, val in zip(("sx", "sy", "sz"), s):
                c.setdefault(ch, []).append([f, round(val, 5)])
    return curves


def _sample_field_clip(
    src: LoadedSource,
    clip: dict | None,
    dq_frames: int,
    scale: float,
    donor_bones: list[dict],
    first_mesh: int,
    carrier_to_src: dict[int, int],
    carrier_parent_src: dict[int, int | None],
) -> dict[str, dict[str, list]]:
    """Field clip on donor carrier joints: rotation + translation ONLY (no scale channels)."""
    step = 2 if dq_frames > 2 else 1
    samples = sorted(set(list(range(0, dq_frames, step)) + [dq_frames]))
    curves: dict[str, dict[str, list]] = {}
    prev_euler: dict[int, list[float]] = {}

    for f in samples:
        u = (f / dq_frames) if dq_frames > 0 else 0.0
        if clip is not None:
            worlds = src.sample_clip_world(clip, u, scale)
        else:
            # rest worlds
            worlds = [None] * len(src.joints)
            for ji, j in enumerate(src.joints):
                lm = j["local_mat"].copy()
                lm[:3, 3] *= scale
                worlds[ji] = (worlds[j["parent"]] @ lm) if j["parent"] >= 0 else lm  # type: ignore[operator]
        for ci in range(2, first_mesh):
            bname = donor_bones[ci]["name"]
            if ci in carrier_to_src:
                sji = carrier_to_src[ci]
                p_sji = carrier_parent_src[ci]
                if p_sji is not None:
                    local_m = np.linalg.inv(worlds[p_sji]) @ worlds[sji]
                else:
                    local_m = worlds[sji]
                t, r, _s = _mat4_to_trs(local_m)
                if ci in prev_euler:
                    r = [_unwrap_angle(prev_euler[ci][k], r[k]) for k in range(3)]
                prev_euler[ci] = r
            else:
                t = [0.0, 0.0, 0.0]
                r = [0.0, 0.0, 0.0]
            c = curves.setdefault(bname, {})
            for ch, val in zip(("tx", "ty", "tz"), t):
                c.setdefault(ch, []).append([f, round(val, 5)])
            for ch, val in zip(("rx", "ry", "rz"), r):
                c.setdefault(ch, []).append([f, round(val, 5)])
    return curves


def run_import(spec: dict) -> dict:
    source_path = Path(spec["source"])
    if not source_path.is_absolute():
        source_path = ROOT / source_path
    family = str(spec["family"])
    variant = str(spec.get("variant") or "a")
    btl_fam = str(spec.get("btl_from") or family)
    scale = float(spec.get("scale", 1.0))
    bone_map: dict[str, str] = {str(k): str(v) for k, v in (spec.get("bone_map") or {}).items() if v}
    attach_req: dict[str, str] = {str(k): str(v) for k, v in (spec.get("attach_bones") or {}).items() if v}
    battle_clip_map: dict[str, str] = {str(k): str(v) for k, v in (spec.get("battle_clip_map") or {}).items() if v}
    field_clip_map: dict[str, str] = {str(k): str(v) for k, v in (spec.get("field_clip_map") or {}).items() if v}
    add_field_bxon = bool(spec.get("add_field_bxon", True))
    mod_dir = Path(spec.get("mod_dir") or (ROOT / "mod"))
    if not mod_dir.is_absolute():
        mod_dir = ROOT / mod_dir
    work_dir = Path(spec.get("work_dir") or (ROOT / "build" / "monster_import" / f"{family}{variant}"))
    if not work_dir.is_absolute():
        work_dir = ROOT / work_dir
    work_dir.mkdir(parents=True, exist_ok=True)

    src = LoadedSource(source_path)
    if not src.meshes:
        raise ValueError("source glTF/GLB contains no triangle meshes")
    if not src.joints:
        raise ValueError("source glTF/GLB contains no skeleton/nodes")

    scaled_meshes = [{**m, "verts": _scale_verts(m["verts"], scale)} for m in src.meshes]
    tex_paths: list[Path] = []
    for mi, mat in enumerate(src.materials):
        tp = work_dir / f"tex_{mi}.png"
        mat["image"].save(tp)
        tex_paths.append(tp)

    preview_obj = _write_preview_obj(src, scaled_meshes, tex_paths, work_dir)
    src_by_name = {j["name"]: j["index"] for j in src.joints}
    clip_by_name = {c["name"]: c for c in src.clips}
    warnings: list[str] = []
    staged: list[str] = []

    # Donor model & motion bytes
    h_bytes = _extract_member(f"model/{family}{variant}_h.pack", f"model/{family}{variant}_h/{family}{variant}_h.bch", f"{family}{variant}_h.bch")
    l_bytes = _extract_member(f"model/{family}{variant}_l.pack", f"model/{family}{variant}_l/{family}{variant}_l.bch", f"{family}{variant}_l.bch")
    btl_bytes = _extract_member(f"motion/{btl_fam}_btl.pack", f"motion/{btl_fam}_btl/motion_btl.bch", "motion_btl.bch")
    fld_bytes = _extract_member(f"motion/{family}_fld.pack", f"motion/{family}_fld/motion_fld.bch", "motion_fld.bch")
    if h_bytes is None or l_bytes is None:
        raise FileNotFoundError(f"missing retail model BCH for {family}{variant}")

    donor_h = _parse_donor_bch(h_bytes)
    donor_l = _parse_donor_bch(l_bytes)
    donor_h_bch = work_dir / f"donor_{family}{variant}_h.bch"
    donor_l_bch = work_dir / f"donor_{family}{variant}_l.bch"
    donor_h_bch.write_bytes(h_bytes)
    donor_l_bch.write_bytes(l_bytes)

    # ---------------- 1. Battle model (<family><variant>_h.bch) ----------------
    first_appended = donor_h["bone_count"]
    append_bones: list[dict] = []
    for j in src.joints:
        parent_name = src.joints[j["parent"]]["dq_name"] if j["parent"] >= 0 else "N_ALL"
        t = [round(c * scale, 5) for c in j["t"]]
        r = [round(c, 5) for c in j["r"]]
        s = [round(c, 5) for c in j["s"]]
        append_bones.append({"name": j["dq_name"], "parent": parent_name, "t": t, "r": r, "s": s})

    def pick_src_joint(key: str) -> int:
        nm = attach_req.get(key)
        if nm and nm in src_by_name:
            return src_by_name[nm]
        return 0

    focus_ji = pick_src_joint("focus") if "focus" in attach_req else pick_src_joint("head")
    if donor_h["has_focus_point"]:
        append_bones.append(
            {
                "name": "FocusPoint",
                "parent": src.joints[focus_ji]["dq_name"],
                "t": [0.0, 0.0, 0.0],
            }
        )

    def build_bch_from_spec(donor_bch: Path, donor_meta: dict, spec_extra: dict, bone_resolver, out_name: str) -> Path:
        textures = [{"name": f"imp_{family}_{mi}", "png": str(tp), "format": "RGBA8"} for mi, tp in enumerate(tex_paths)]
        materials = []
        for mi, mat in enumerate(src.materials):
            m_spec = {
                "name": f"imp_{family}_MT_{mi}",
                "template": donor_meta["template_mat"],
                "tex0": f"imp_{family}_{mi}",
                "cull": mat["cull"],
            }
            if mat["alpha_test"] is not None:
                m_spec["alpha_test"] = mat["alpha_test"]
            materials.append(m_spec)

        meshes_spec = []
        for sm in scaled_meshes:
            for b_verts, b_tris in _split_mesh_for_palette(sm["verts"], sm["tris"], bone_resolver):
                meshes_spec.append(
                    {
                        "material": f"imp_{family}_MT_{sm['material']}",
                        "template_mesh": donor_meta["template_mesh"],
                        "skin": "smooth",
                        "verts": b_verts,
                        "tris": b_tris,
                    }
                )
        sp_json = {
            "donor": str(donor_bch),
            "keep_textures": True,
            "textures": textures,
            "materials": materials,
            "meshes": meshes_spec,
            **spec_extra,
        }
        sp_path = work_dir / f"{out_name}_spec.json"
        sp_path.write_text(json.dumps(sp_json), encoding="utf-8")
        out_bch = work_dir / f"{out_name}.bch"
        res = subprocess.run([str(BCHBUILD), "build", str(sp_path), str(out_bch)], capture_output=True, text=True)
        if res.returncode != 0:
            raise RuntimeError(f"BchBuild build {out_name} failed:\n{res.stdout[-1500:]}\n{res.stderr[-1500:]}")
        return out_bch

    h_out_bch = build_bch_from_spec(
        donor_h_bch,
        donor_h,
        {"append_bones": append_bones},
        lambda v: (first_appended + v["b0"], v["w0"], first_appended + v["b1"], v["w1"]),
        f"{family}{variant}_h",
    )
    h_pack_out = mod_dir / "romfs" / "3d" / "model" / f"{family}{variant}_h.pack"
    rebuild_pack(ROMFS_3D / "model" / f"{family}{variant}_h.pack", f"{family}{variant}_h.bch", h_out_bch, h_pack_out)
    staged.append(f"3d/model/{family}{variant}_h.pack")

    # ---------------- 2. Field model (<family><variant>_l.bch) ----------------
    l_bones = [dict(b) for b in donor_l["bones"]]
    first_mesh = next((i for i, b in enumerate(l_bones) if b["name"] == "mesh"), len(l_bones))
    carrier_idx_by_name = {l_bones[i]["name"]: i for i in range(2, first_mesh)}

    # Source joint -> carrier index mapping
    src_to_carrier: dict[int, int] = {}
    carrier_to_src: dict[int, int] = {}
    for s_name, c_name in bone_map.items():
        if s_name in src_by_name and c_name in carrier_idx_by_name:
            sji = src_by_name[s_name]
            ci = carrier_idx_by_name[c_name]
            if ci not in carrier_to_src:
                src_to_carrier[sji] = ci
                carrier_to_src[ci] = sji

    if not src_to_carrier and first_mesh > 2:
        src_to_carrier[0] = 2
        carrier_to_src[2] = 0
        warnings.append("no bones were mapped to field carriers; bound whole field model to first donor joint")

    # Resolve parent carrier for each mapped joint, and compute exact parent-relative rest pose
    rest_worlds = [None] * len(src.joints)
    for ji, j in enumerate(src.joints):
        lm = j["local_mat"].copy()
        lm[:3, 3] *= scale
        rest_worlds[ji] = (rest_worlds[j["parent"]] @ lm) if j["parent"] >= 0 else lm  # type: ignore[operator]

    carrier_parent_src: dict[int, int | None] = {}
    for ci in range(2, first_mesh):
        if ci in carrier_to_src:
            sji = carrier_to_src[ci]
            cur_p = src.joints[sji]["parent"]
            p_ci = 1  # N_ALL
            p_sji = None
            while cur_p >= 0:
                if cur_p in src_to_carrier:
                    p_ci = src_to_carrier[cur_p]
                    p_sji = cur_p
                    break
                cur_p = src.joints[cur_p]["parent"]
            carrier_parent_src[ci] = p_sji
            local_m = (np.linalg.inv(rest_worlds[p_sji]) @ rest_worlds[sji]) if p_sji is not None else rest_worlds[sji]
            t, r, s = _mat4_to_trs(local_m)
            l_bones[ci].update(
                {
                    "parent": p_ci,
                    "t": [round(x, 5) for x in t],
                    "r": [round(x, 5) for x in r],
                    "s": [round(x, 5) for x in s],
                }
            )
        else:
            l_bones[ci].update({"parent": 1, "t": [0.0, 0.0, 0.0], "r": [0.0, 0.0, 0.0], "s": [1.0, 1.0, 1.0]})

    fallback_carrier = min(carrier_to_src) if carrier_to_src else (2 if first_mesh > 2 else 1)

    def resolve_field_carrier(ji: int) -> int:
        cur = ji
        while cur >= 0:
            if cur in src_to_carrier:
                return src_to_carrier[cur]
            cur = src.joints[cur]["parent"]
        return fallback_carrier

    def field_bone_resolver(v: dict) -> tuple[int, float, int, float]:
        c0 = resolve_field_carrier(v["b0"])
        c1 = resolve_field_carrier(v["b1"])
        if c0 == c1:
            return c0, 1.0, c0, 0.0
        return c0, v["w0"], c1, v["w1"]

    l_out_bch = build_bch_from_spec(
        donor_l_bch,
        donor_l,
        {"skeleton": l_bones},
        field_bone_resolver,
        f"{family}{variant}_l",
    )
    l_pack_out = mod_dir / "romfs" / "3d" / "model" / f"{family}{variant}_l.pack"
    rebuild_pack(ROMFS_3D / "model" / f"{family}{variant}_l.pack", f"{family}{variant}_l.bch", l_out_bch, l_pack_out)
    staged.append(f"3d/model/{family}{variant}_l.pack")

    # ---------------- 3. Battle motion (motion_btl.bch) ----------------
    if btl_bytes is not None:
        donor_btl_bch = work_dir / "donor_motion_btl.bch"
        donor_btl_bch.write_bytes(btl_bytes)
        btl_meta = {c["name"]: c for c in _clips_of_bch(btl_bytes)}
        btl_clips_spec: dict[str, dict] = {}
        for dq_clip, src_clip_name in battle_clip_map.items():
            if dq_clip not in btl_meta or src_clip_name not in clip_by_name:
                continue
            btl_clips_spec[dq_clip] = _sample_battle_clip(src, clip_by_name[src_clip_name], btl_meta[dq_clip]["frames"], scale)
        if btl_clips_spec:
            sp_btl = work_dir / f"{family}_btl_anims.json"
            sp_btl.write_text(json.dumps({"clips": btl_clips_spec}), encoding="utf-8")
            btl_out_bch = work_dir / "motion_btl.bch"
            res = subprocess.run([str(BCHBUILD), "anims", str(donor_btl_bch), str(sp_btl), str(btl_out_bch)], capture_output=True, text=True)
            if res.returncode != 0:
                raise RuntimeError(f"BchBuild anims (battle) failed:\n{res.stdout[-1500:]}\n{res.stderr[-1500:]}")
        else:
            btl_out_bch = donor_btl_bch
        btl_pack_out = mod_dir / "romfs" / "3d" / "motion" / f"{family}_btl.pack"
        rebuild_pack(ROMFS_3D / "motion" / f"{btl_fam}_btl.pack", "motion_btl.bch", btl_out_bch, btl_pack_out)
        staged.append(f"3d/motion/{family}_btl.pack")

    # ---------------- 4. Field motion (motion_fld.bch + field.bxon) ----------------
    if fld_bytes is not None:
        donor_fld_bch = work_dir / "donor_motion_fld.bch"
        donor_fld_bch.write_bytes(fld_bytes)
        fld_meta = _clips_of_bch(fld_bytes)
        fld_clips_spec: dict[str, dict] = {}
        for cmeta in fld_meta:
            dq_clip = cmeta["name"]
            src_clip_name = field_clip_map.get(dq_clip)
            if src_clip_name and src_clip_name in clip_by_name:
                fld_clips_spec[dq_clip] = _sample_field_clip(
                    src,
                    clip_by_name[src_clip_name],
                    cmeta["frames"],
                    scale,
                    l_bones,
                    first_mesh,
                    carrier_to_src,
                    carrier_parent_src,
                )
            elif field_clip_map:
                # Re-pose unmapped field clips into the new rest carriers so donor poses don't contort the model
                fld_clips_spec[dq_clip] = _sample_field_clip(
                    src,
                    None,
                    cmeta["frames"],
                    scale,
                    l_bones,
                    first_mesh,
                    carrier_to_src,
                    carrier_parent_src,
                )

        if fld_clips_spec:
            sp_fld = work_dir / f"{family}_fld_anims.json"
            sp_fld.write_text(json.dumps({"clips": fld_clips_spec, "inplace": True}), encoding="utf-8")
            fld_out_bch = work_dir / "motion_fld.bch"
            res = subprocess.run([str(BCHBUILD), "anims", str(donor_fld_bch), str(sp_fld), str(fld_out_bch)], capture_output=True, text=True)
            if res.returncode != 0:
                raise RuntimeError(f"BchBuild anims (field) failed:\n{res.stdout[-1500:]}\n{res.stderr[-1500:]}")
        else:
            fld_out_bch = donor_fld_bch

        retail_fld_pk = ROMFS_3D / "motion" / f"{family}_fld.pack"
        retail_has_bxon = any(e.name == "field.bxon" for e in Pack.parse(retail_fld_pk.read_bytes()).entries)
        base_fld_pk = retail_fld_pk if (retail_has_bxon or not add_field_bxon) else (ROMFS_3D / "motion" / "m161_fld.pack")
        fld_pack_out = mod_dir / "romfs" / "3d" / "motion" / f"{family}_fld.pack"
        rebuild_pack(base_fld_pk, "motion_fld.bch", fld_out_bch, fld_pack_out)
        staged.append(f"3d/motion/{family}_fld.pack")

    attach_out = {
        "head_bone": src.joints[pick_src_joint("head")]["dq_name"],
        "root_bone": src.joints[pick_src_joint("root")]["dq_name"],
        "body_bone": src.joints[pick_src_joint("body")]["dq_name"],
        "focus_bone": "FocusPoint" if donor_h["has_focus_point"] else src.joints[focus_ji]["dq_name"],
        "hit_bone": src.joints[pick_src_joint("hit")]["dq_name"],
    }

    return {
        "family": family,
        "variant": variant,
        "staged": staged,
        "preview_obj": str(preview_obj),
        "attach_bones": attach_out,
        "warnings": warnings,
    }


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)

    p_src = sub.add_parser("inspect-source", help="inspect a source glTF/GLB skeleton, clips, meshes and bounds")
    p_src.add_argument("source", help="path to .glb or .gltf")

    p_fam = sub.add_parser("inspect-family", help="inspect a DQXI monster family's donor skeleton and clips")
    p_fam.add_argument("family", help="model family code (e.g. m160)")
    p_fam.add_argument("--variant", default="a", help="variant letter (default a)")
    p_fam.add_argument("--btl-from", default=None, help="override battle donor family")

    p_imp = sub.add_parser("import", help="import a glTF/GLB monster model and animations into the mod")
    p_imp.add_argument("--spec", required=True, help="JSON spec path, or '-' for stdin")

    args = ap.parse_args()
    try:
        if args.cmd == "inspect-source":
            res = inspect_source(Path(args.source))
        elif args.cmd == "inspect-family":
            res = inspect_family(args.family, variant=args.variant, btl_from=args.btl_from)
        else:
            raw = sys.stdin.read() if args.spec == "-" else Path(args.spec).read_text(encoding="utf-8")
            res = run_import(json.loads(raw))
    except Exception as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1

    print(json.dumps(res))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
