"""Lightweight probes + preview cards for geometry caches (.bgeo / .vdb / …).

Design constraints (see upgrade spec 2-1):
- NEVER load a full cache. Probing reads bounded byte ranges only.
- .vdb    : parse the header (magic, file/library version) and, best-effort,
            the grid descriptors (names, delayed-load voxel counts / bounds).
            Any structural surprise aborts cleanly, keeping what was parsed.
- .geo    : ASCII Houdini JSON — point/prim counts sniffed by regex from the
            head; point positions fully parsed only for small files, giving a
            real point-cloud render (bbox wireframe + <=50k points, pure PIL).
- .bgeo   : Houdini binary JSON — recognised by magic; counts not parsed
            (binary token stream), rendered as an info card.
- .bgeo.sc / .sc / .bgeo.gz : compressed containers (blosc/gzip) — no
            decompression dependency, rendered as an info card.
- Sequences (name.1001.ext …) are detected with a minimal regex; only the
  representative (middle) frame gets a thumbnail.

Failures are logged (never silently swallowed) and the caller falls back to
the OS file icon.
"""

from __future__ import annotations

import json
import logging
import math
import re
import struct
from dataclasses import dataclass, field
from pathlib import Path
from typing import Optional

log = logging.getLogger(__name__)

# Longest-match-first: "fire.1001.bgeo.sc" must strip ".bgeo.sc", not ".sc".
GEO_CACHE_SUFFIXES = (".bgeo.sc", ".bgeo.gz", ".vdb.sc", ".bgeo", ".vdb", ".geo", ".sc")

_VDB_MAGIC = b"\x20BDV\x00\x00\x00\x00"      # int64 0x56444220 little-endian
_BJSON_MAGIC = b"\x7fbJSON"                   # Houdini binary-JSON stream

_MAX_CLOUD_POINTS = 50_000
_GEO_FULL_PARSE_LIMIT = 32 * 1024 * 1024      # ASCII .geo full-parse size cap


def is_geo_cache(name: str) -> bool:
    """True if *name* looks like a geometry/volume cache file."""
    low = name.lower()
    return any(low.endswith(s) for s in GEO_CACHE_SUFFIXES)


def cache_suffix(name: str) -> str:
    """The matched cache suffix ('.bgeo.sc', '.vdb', …) or ''."""
    low = name.lower()
    for s in GEO_CACHE_SUFFIXES:
        if low.endswith(s):
            return s
    return ""


def geo_kind(name: str) -> str:
    s = cache_suffix(name)
    return {
        ".vdb": "OpenVDB volume",
        ".vdb.sc": "OpenVDB volume (compressed)",
        ".geo": "Houdini geometry (ASCII)",
        ".bgeo": "Houdini geometry (binary)",
        ".bgeo.sc": "Houdini geometry (blosc)",
        ".bgeo.gz": "Houdini geometry (gzip)",
        ".sc": "Compressed cache",
    }.get(s, "Geometry cache")


# ── Sequence detection ────────────────────────────────────────────────────────
# Minimal per spec: name.1001.ext / name_1001.ext (3-6 digit frame), plus the
# literal $F token Houdini leaves in unexpanded paths.

_SEQ_RE = re.compile(r"^(?P<base>.+?)[._](?P<frame>\d{3,6})$")
_FVAR_RE = re.compile(r"[._]\$F\d*$", re.IGNORECASE)


@dataclass
class SequenceInfo:
    base: str                  # "fire"  (for fire.1001.bgeo.sc)
    suffix: str                # ".bgeo.sc"
    start: int
    end: int
    count: int
    representative: Path       # middle frame — the only thumbnail target

    def summary(self) -> str:
        return f"{self.start}-{self.end} ({self.count} frames)"


def _split_frame(name: str) -> "tuple[str, int, str] | None":
    """'fire.1001.bgeo.sc' -> ('fire', 1001, '.bgeo.sc'); None if not a frame."""
    suffix = cache_suffix(name)
    if not suffix:
        return None
    head = name[: len(name) - len(suffix)]
    m = _SEQ_RE.match(head)
    if not m:
        return None
    return m.group("base"), int(m.group("frame")), suffix


def detect_sequence(path: Path) -> Optional[SequenceInfo]:
    """If *path* is one frame of a cache sequence, describe the sequence."""
    parts = _split_frame(path.name)
    if parts is None:
        return None
    base, _frame, suffix = parts

    frames: list[tuple[int, str]] = []
    try:
        for sib in path.parent.iterdir():
            p = _split_frame(sib.name)
            if p is not None and p[0] == base and p[2] == suffix:
                frames.append((p[1], sib.name))
    except OSError:
        return None
    if len(frames) < 2:
        return None

    frames.sort()
    nums = [f for f, _ in frames]
    mid_name = frames[len(frames) // 2][1]
    return SequenceInfo(
        base=base, suffix=suffix,
        start=nums[0], end=nums[-1], count=len(frames),
        representative=path.parent / mid_name,
    )


# ── Probing ───────────────────────────────────────────────────────────────────

@dataclass
class GeoInfo:
    path: Path
    kind: str
    size: int = 0
    point_count: Optional[int] = None
    prim_count: Optional[int] = None
    vdb_file_version: Optional[int] = None
    vdb_lib_version: Optional[str] = None
    grid_names: list[str] = field(default_factory=list)
    voxel_count: Optional[int] = None
    note: str = ""


def probe(path: Path) -> GeoInfo:
    """Bounded-read probe of a cache file. Never raises; failures are logged
    and reflected in .note while keeping whatever was parsed."""
    info = GeoInfo(path=path, kind=geo_kind(path.name))
    try:
        info.size = path.stat().st_size
    except OSError:
        pass

    low = path.name.lower()
    try:
        with open(path, "rb") as f:
            head = f.read(8)
            if head.startswith(_VDB_MAGIC[:4]) and low.endswith(".vdb"):
                f.seek(0)
                _probe_vdb(f, info)
            elif head.startswith(_BJSON_MAGIC[:6]):
                info.note = "binary stream (counts not parsed)"
            elif low.endswith(".geo"):
                f.seek(0)
                _probe_geo_text(f.read(65536), info)
    except OSError as exc:
        log.warning("geo probe failed for %s: %s", path, exc)
        info.note = "unreadable"
    return info


def _probe_geo_text(head: bytes, info: GeoInfo) -> None:
    """Sniff point/prim counts from the head of an ASCII Houdini .geo file."""
    m = re.search(rb'"pointcount"\s*,\s*(\d+)', head)
    if m:
        info.point_count = int(m.group(1))
    m = re.search(rb'"primitivecount"\s*,\s*(\d+)', head)
    if m:
        info.prim_count = int(m.group(1))


class _VdbStop(Exception):
    """Internal: abort VDB header parsing (validation surprise)."""


def _probe_vdb(f, info: GeoInfo) -> None:
    """Best-effort OpenVDB header/grid-descriptor parse (bounded, validated).

    Guaranteed fields on any modern .vdb: file version, library version.
    Grid names / delayed-load voxel counts are extracted while the stream
    matches the expected layout; the first surprise stops parsing cleanly.
    """
    def _u32() -> int:
        b = f.read(4)
        if len(b) != 4:
            raise _VdbStop("truncated u32")
        return struct.unpack("<I", b)[0]

    def _u64() -> int:
        b = f.read(8)
        if len(b) != 8:
            raise _VdbStop("truncated u64")
        return struct.unpack("<Q", b)[0]

    def _str(max_len: int = 4096) -> str:
        n = _u32()
        if n > max_len:
            raise _VdbStop(f"string len {n}")
        b = f.read(n)
        if len(b) != n:
            raise _VdbStop("truncated string")
        return b.decode("utf-8", "replace")

    try:
        if f.read(8) != _VDB_MAGIC:
            raise _VdbStop("bad magic")
        file_version = _u32()
        if not (100 <= file_version <= 2000):
            raise _VdbStop(f"implausible file version {file_version}")
        info.vdb_file_version = file_version
        if file_version >= 211:
            major, minor = _u32(), _u32()
            if major > 100 or minor > 1000:
                raise _VdbStop("implausible library version")
            info.vdb_lib_version = f"{major}.{minor}"

        has_offsets = f.read(1)
        if len(has_offsets) != 1:
            raise _VdbStop("truncated")
        has_offsets = bool(has_offsets[0])

        if file_version >= 220:                 # per-file compression flag
            if len(f.read(1)) != 1:
                raise _VdbStop("truncated compression byte")
        if file_version >= 224:                 # 36-char ASCII uuid
            uuid = f.read(36)
            if len(uuid) != 36 or not all(c in b"0123456789abcdefABCDEF-" for c in uuid):
                raise _VdbStop("unexpected uuid layout")

        # File-level metadata map: count, then (name, type, size+bytes) entries.
        meta_count = _u32()
        if meta_count > 64:
            raise _VdbStop(f"implausible metadata count {meta_count}")
        for _ in range(meta_count):
            _str(256)                            # name
            _str(64)                             # type
            nbytes = _u32()
            if nbytes > 1_000_000:
                raise _VdbStop("oversized metadata value")
            f.seek(nbytes, 1)

        grid_count = _u32()
        if grid_count > 4096:
            raise _VdbStop(f"implausible grid count {grid_count}")

        total_voxels = 0
        voxels_seen = False
        for _ in range(min(grid_count, 32)):
            name = _str(512)
            grid_type = _str(256)
            info.grid_names.append(name.split("\x1e")[0])   # strip uniqueness tag
            if info.vdb_file_version >= 216:
                _str(512)                        # instance parent
            end_pos = None
            if has_offsets:
                _u64()                           # grid byte offset
                _u64()                           # block/tree offset
                end_pos = _u64()                 # end offset -> next descriptor
            # Grid-level metadata: may carry delayed-load stats.
            gmeta_count = _u32()
            if gmeta_count > 256:
                raise _VdbStop("implausible grid metadata count")
            for _ in range(gmeta_count):
                mname = _str(256)
                mtype = _str(64)
                nbytes = _u32()
                if nbytes > 1_000_000:
                    raise _VdbStop("oversized grid metadata value")
                val = f.read(nbytes)
                if len(val) != nbytes:
                    raise _VdbStop("truncated grid metadata value")
                if mname == "file_voxel_count" and mtype == "int64" and nbytes == 8:
                    total_voxels += struct.unpack("<q", val)[0]
                    voxels_seen = True
            if end_pos is not None:
                size = info.size or 0
                if not (0 < end_pos <= size):
                    raise _VdbStop("bad grid end offset")
                f.seek(end_pos)
            else:
                break                            # can't skip tree data safely
        if voxels_seen:
            info.voxel_count = total_voxels
        if grid_count > len(info.grid_names):
            info.note = f"+{grid_count - len(info.grid_names)} more grids"
    except _VdbStop as exc:
        # Keep whatever was parsed; this is expected for unknown layouts.
        log.info("vdb header partially parsed for %s (%s)", info.path.name, exc)
        if not info.note:
            info.note = "partial header"


# ── ASCII .geo point extraction (small files only) ────────────────────────────

def _pairs_to_dict(seq) -> dict:
    """Houdini JSON uses flat [key, value, key, value, …] arrays."""
    if not isinstance(seq, list) or len(seq) % 2:
        raise ValueError("not a pair list")
    return {seq[i]: seq[i + 1] for i in range(0, len(seq), 2)
            if isinstance(seq[i], str)}


def load_geo_points(path: Path, max_points: int = _MAX_CLOUD_POINTS):
    """Parse point positions from a small ASCII .geo. Returns (points, bbox)
    or None. Only the simple 'tuples' / flat 'rawpagedata' encodings are
    supported — anything else falls back to the info card."""
    try:
        if path.stat().st_size > _GEO_FULL_PARSE_LIMIT:
            return None
        root = json.loads(path.read_text(encoding="utf-8", errors="strict"))
        top = _pairs_to_dict(root)
        attrs = _pairs_to_dict(top.get("attributes", []))
        pt_attrs = attrs.get("pointattributes", [])
        values = None
        for attr in pt_attrs:
            if not (isinstance(attr, list) and len(attr) == 2):
                continue
            meta = _pairs_to_dict(attr[0])
            if meta.get("name") == "P":
                values = _pairs_to_dict(attr[1]).get("values")
                break
        if values is None:
            return None
        vals = _pairs_to_dict(values)
        pts: list[tuple[float, float, float]] = []
        if "tuples" in vals:
            for t in vals["tuples"]:
                pts.append((float(t[0]), float(t[1]), float(t[2])))
        elif "rawpagedata" in vals:
            packing = vals.get("packing")
            if packing not in (None, [3]):
                return None
            flat = vals["rawpagedata"]
            for i in range(0, len(flat) - 2, 3):
                pts.append((float(flat[i]), float(flat[i + 1]), float(flat[i + 2])))
        else:
            return None
        if not pts:
            return None
        xs = [p[0] for p in pts]; ys = [p[1] for p in pts]; zs = [p[2] for p in pts]
        bbox = ((min(xs), min(ys), min(zs)), (max(xs), max(ys), max(zs)))
        if len(pts) > max_points:
            step = len(pts) // max_points + 1
            pts = pts[::step]
        return pts, bbox
    except (OSError, ValueError, TypeError, KeyError, json.JSONDecodeError) as exc:
        log.info("geo point parse skipped for %s (%s)", path.name, exc)
        return None


# ── Rendering (pure Pillow, no matplotlib) ────────────────────────────────────

_BG = (16, 20, 18)
_ACCENT = (232, 125, 176)        # matches the Synapse "cache" pink
_TEXT = (222, 225, 218)
_DIM = (140, 146, 138)


def _fonts():
    from PIL import ImageFont
    try:
        big = ImageFont.truetype("segoeui.ttf", 44)
        med = ImageFont.truetype("segoeui.ttf", 22)
        small = ImageFont.truetype("segoeui.ttf", 17)
    except OSError:
        big = med = small = ImageFont.load_default()
    return big, med, small


def _human_size(n: int) -> str:
    for unit in ("B", "KB", "MB", "GB", "TB"):
        if n < 1024 or unit == "TB":
            return f"{n:.0f} {unit}" if unit == "B" else f"{n:.1f} {unit}"
        n /= 1024
    return f"{n} B"


def render_card(info: GeoInfo, seq: Optional[SequenceInfo],
                out_path: Path, size=(512, 512)) -> bool:
    """Text info card (used when no point cloud is renderable)."""
    from PIL import Image, ImageDraw
    W, H = size
    img = Image.new("RGB", (W, H), _BG)
    d = ImageDraw.Draw(img)
    big, med, small = _fonts()

    d.rectangle([0, 0, W, 6], fill=_ACCENT)
    ext = cache_suffix(info.path.name).lstrip(".").upper() or "CACHE"
    d.text((32, 60), ext, font=big, fill=_ACCENT)
    d.text((32, 128), info.kind, font=med, fill=_TEXT)

    y = 190
    lines: list[str] = []
    name = info.path.name
    lines.append(name if len(name) <= 40 else name[:39] + "…")
    if seq is not None:
        lines.append(f"Sequence  {seq.summary()}")
    if info.point_count is not None:
        lines.append(f"{info.point_count:,} points"
                     + (f" · {info.prim_count:,} prims" if info.prim_count else ""))
    if info.voxel_count is not None:
        lines.append(f"{info.voxel_count:,} voxels")
    if info.grid_names:
        shown = ", ".join(info.grid_names[:4])
        lines.append(f"Grids: {shown}" + (" …" if len(info.grid_names) > 4 else ""))
    if info.vdb_lib_version:
        lines.append(f"OpenVDB {info.vdb_lib_version} (file v{info.vdb_file_version})")
    if info.size:
        lines.append(_human_size(info.size))
    if info.note:
        lines.append(info.note)

    for line in lines:
        d.text((32, y), line, font=small, fill=_DIM if y > 220 else _TEXT)
        y += 30

    out_path.parent.mkdir(parents=True, exist_ok=True)
    img.save(str(out_path), "JPEG", quality=85)
    return True


def render_point_cloud(points, bbox, info: GeoInfo, seq: Optional[SequenceInfo],
                       out_path: Path, size=(512, 512)) -> bool:
    """Orthographic bbox wireframe + point cloud (pure PIL, <=50k points)."""
    from PIL import Image, ImageDraw
    W, H = size
    img = Image.new("RGB", (W, H), _BG)
    d = ImageDraw.Draw(img)

    (x0, y0, z0), (x1, y1, z1) = bbox
    cx, cy, cz = (x0 + x1) / 2, (y0 + y1) / 2, (z0 + z1) / 2
    span = max(x1 - x0, y1 - y0, z1 - z0) or 1.0

    az, el = math.radians(-35.0), math.radians(22.0)
    ca, sa, ce, se = math.cos(az), math.sin(az), math.cos(el), math.sin(el)
    scale = (min(W, H) * 0.72) / span

    def proj(x, y, z):
        x, y, z = x - cx, y - cy, z - cz
        u = x * ca - z * sa
        w = x * sa + z * ca
        v = y * ce - w * se
        return W / 2 + u * scale, H / 2 + 30 - v * scale

    corners = [(xx, yy, zz) for xx in (x0, x1) for yy in (y0, y1) for zz in (z0, z1)]
    edges = [(a, b) for i, a in enumerate(corners) for b in corners[i + 1:]
             if sum(1 for p, q in zip(a, b) if p != q) == 1]
    for a, b in edges:
        d.line([proj(*a), proj(*b)], fill=(70, 78, 72), width=1)

    px = img.load()
    for p in points:
        u, v = proj(*p)
        if 0 <= u < W and 0 <= v < H:
            px[int(u), int(v)] = (200, 220, 235)

    big, med, small = _fonts()
    d.rectangle([0, 0, W, 6], fill=_ACCENT)
    label = info.path.name
    if seq is not None:
        label += f"   ·   {seq.summary()}"
    d.text((16, H - 58), label if len(label) <= 52 else label[:51] + "…",
           font=small, fill=_TEXT)
    sub = f"{info.point_count:,} points" if info.point_count else f"{len(points):,} pts (sampled)"
    d.text((16, H - 32), sub, font=small, fill=_DIM)

    out_path.parent.mkdir(parents=True, exist_ok=True)
    img.save(str(out_path), "JPEG", quality=85)
    return True


def generate_geo_preview(path: Path, out_path: Path, size=(512, 512),
                         seq: Optional[SequenceInfo] = None) -> bool:
    """Produce a 512px thumbnail for a cache file: point cloud when the format
    allows a cheap parse (ASCII .geo), info card otherwise. Returns success;
    failures are logged and the caller falls back to the OS icon."""
    try:
        info = probe(path)
        if path.name.lower().endswith(".geo"):
            loaded = load_geo_points(path)
            if loaded is not None:
                pts, bbox = loaded
                return render_point_cloud(pts, bbox, info, seq, out_path, size)
        return render_card(info, seq, out_path, size)
    except Exception:
        log.exception("geo preview generation failed for %s", path)
        return False
