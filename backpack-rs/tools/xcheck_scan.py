"""Cross-check: scan one synthetic library with the Python core and the Rust
core (examples/dump_scan.rs) and diff the results field by field.

    python backpack-rs/tools/xcheck_scan.py            # temp library
    python backpack-rs/tools/xcheck_scan.py D:/BACKPACK  # an existing library (read-only scan)

The synthetic library covers the scanner's edge cases: name/Quixel previews,
resolution sub-folders, PBR-keyword sub-folders, deep containers, unicode and
mixed-case names, hidden/skip dirs, model folders with bundled textures,
loose files of every type, sidecars (incl. a broken one) and preview caches.
"""

import json
import subprocess
import sys
import tempfile
from dataclasses import asdict
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO))

from PIL import Image  # noqa: E402

from backpack.core import metadata, preview, scanner  # noqa: E402
from backpack.core.folder_model import build_folder_tree  # noqa: E402


def _img(p: Path, size=(16, 16)):
    p.parent.mkdir(parents=True, exist_ok=True)
    Image.new("RGB", size, (90, 120, 30)).save(p)


def _raw(p: Path, data: bytes = b"x"):
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_bytes(data)


def _json(p: Path, obj):
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(obj if isinstance(obj, str) else json.dumps(obj, ensure_ascii=False), encoding="utf-8")


def build_library(root: Path) -> None:
    A = root / "ASSETS"
    PBR = A / "Materials" / "PBR_Materials"

    m = PBR / "SOURCE_Poly" / "Brick_Wall_4K"
    for s in ["Albedo", "Normal", "Roughness", "AO", "Height"]:
        _img(m / f"Brick_Wall_4K_{s}.jpg")
    _img(m / "Brick_Wall_4K.jpg")                       # name preview
    _raw(m / "Brick_Wall_4K_Displacement.exr")
    _raw(m / "notes.txt")
    _raw(m / "thumbs.db")

    q = PBR / "SOURCE_Quixel" / "rock_vdgbbcxa"        # <hash>/{2K,4K}/
    for res in ["2K", "4K"]:
        for s in ["Albedo", "Normal", "Roughness", "Displacement"]:
            _img(q / res / f"vdgbbcxa_{res}_{s}.jpg")
    _img(q / "vdgbbcxa_Preview.png")

    st = PBR / "SOURCE_Struct" / "Metal_Plate"         # PBR-keyword sub-folders
    _img(st / "Albedo" / "plate.png")
    _img(st / "Normal" / "plate.png")
    _img(st / "Rough" / "plate_r.png")

    deep = PBR / "SOURCE_Deep" / "Stone" / "Granite" / "Polished Granite v2.1"
    _img(deep / "Polished_Granite_basecolor.png")
    _img(deep / "Polished_Granite_normalgl.png")
    _img(deep / "Polished_Granite_rgh.png")
    uni = PBR / "SOURCE_Deep" / "Stone" / "돌_텍스처"
    _img(uni / "돌_albedo.png")
    _img(uni / "돌_nrm.png")

    case = PBR / "SOURCE_Case"
    for n in ["alpha_mat", "Beta_Mat", "gamma_MAT", "Zeta-2K", "eta 512"]:
        _img(case / n / f"{n}_col.png")
    _img(case / "Photo_Pack" / "IMG_0001.jpg")
    _img(case / "Photo_Pack" / "IMG_0002.jpg")
    _img(case / ".hidden_mat" / "x_albedo.png")
    _img(case / "__MACOSX" / "y_albedo.png")
    _img(case / "alpha_mat" / ".preview" / "cached.png")
    _img(case / "Thumb_Mat" / "Thumb_Mat_thumbnail.png")
    _img(case / "Thumb_Mat" / "Thumb_Mat_spec.tga")
    _raw(case / "HDR_Mat" / "HDR_Mat_preview.hdr")
    _img(case / "HDR_Mat" / "HDR_Mat_bump.bmp")

    M = A / "Models" / "3D_Assets"
    b = M / "Kitbash" / "Barrel_01"
    _raw(b / "barrel.fbx")
    _raw(b / "barrel_LOD1.obj")
    _img(b / "Textures" / "barrel_albedo.png")
    _img(b / "Textures" / "barrel_normal.png")
    _img(b / "Barrel_01.jpg")
    _raw(M / "Kitbash" / "Crate" / "Meshes" / "crate.fbx")
    _img(M / "Kitbash" / "Crate" / "Meshes" / "crate_diff.png")
    sc = M / "Scenes" / "Shot_010"
    _raw(sc / "shot_v001.hip")
    _raw(sc / "shot_v002.hipnc")
    _img(sc / "render_preview.jpg")
    f = A / "Models" / "Foliages" / "Tree_A"
    _img(f / "tree_billboard.png")
    _img(f / "tree_billboard_normal.png")

    T = A / "Images" / "Textures"
    _img(T / "noise_pattern_4K.png")
    _img(T / "decals" / "scratch_01_2K.png")
    _img(T / "decals" / "deeper" / "Scratch_02.TGA")
    for name in ["tiles.tx", "studio_env.exr", "plain.exr", "sky.hdr", "meta.json", "scene_a.hip",
                 "light.ies", "model.usdz", "readme.txt", "cache.bgeo.sc", "smoke.vdb"]:
        _raw(T / name)
    _img(T / ".hidden.png")
    _img(T / ".preview" / "ghost.png")
    _img(T / ".json" / "ghost2.png")
    _raw(A / "Images" / "HDRI" / "studio.hdr")
    _raw(A / "Images" / "HDRI" / "outdoor_sky_8K.exr")
    _raw(A / "Images" / "Gobos" / "window.ies")
    _img(A / "Images" / "Gobos" / "gobo_pattern.png")
    _img(A / "Images" / "Photos" / "IMG_9999.JPG")

    Qs = A / "Quixel" / "Downloaded" / "surface" / "sand_xyz"
    _img(Qs / "sand_xyz_4K_Albedo.jpg")
    _img(Qs / "sand_xyz_4K_Normal.jpg")
    _img(Qs / "sand_xyz_Preview.png")
    Q3 = A / "Quixel" / "Downloaded" / "3d" / "rock_3d"
    _raw(Q3 / "rock_LOD0.fbx")
    _img(Q3 / "rock_4K_Albedo.jpg")
    Qa = A / "Quixel" / "Downloaded" / "atlas" / "atlas_Decals_tf2hejrr"   # a decal: one folder, many maps
    for m in ("Albedo", "Opacity", "Normal", "Roughness"):
        _img(Qa / ("tf2hejrr_4K_%s.jpg" % m))
    _img(Qa / "tf2hejrr_Preview.png")
    _img(Qa / "Thumbs" / "1k" / "tf2hejrr_1K_Albedo.jpg")
    _img(Qa / "previews" / "tf2hejrr_Popup_3840_sp.jpg")

    _img(A / "Textures" / "legacy_tex.png")              # legacy flat sections
    _raw(A / "Gobo" / "legacy.ies")
    _raw(A / "Other" / "legacy.zip")

    J = root / "cache" / "JSON"
    bw = J / "Materials" / "PBR_Materials" / "SOURCE_Poly" / "Brick_Wall_4K"
    _json(bw / "Brick_Wall_4K.json", {"tags": ["brick", "벽"], "rating": 3, "notes": "n", "extra_key": 1})
    _json(bw / "Brick_Wall_4K_Albedo.json", {"tags": ["albedo-tag"], "favorite": True})
    _json(J / "Materials" / "PBR_Materials" / "SOURCE_Struct" / "Metal_Plate" / "Metal_Plate.json", "{not json")
    _json(J / "Images" / "Textures" / "noise_pattern_4K.json", {"tags": ["noise"], "rating": 5})
    _json(J / "Images" / "Textures" / "decals" / "scratch_01_2K.json", {"notes": "decal"})

    P = root / "cache" / "PREVIEWS"
    pb = P / "Materials" / "PBR_Materials" / "SOURCE_Poly" / "Brick_Wall_4K"
    _img(pb / "Brick_Wall_4K.jpeg")
    _img(pb / "Brick_Wall_4K_Normal.jpeg")
    _img(P / "Materials" / "PBR_Materials" / "SOURCE_Quixel" / "rock_vdgbbcxa" / "2K" / "vdgbbcxa_2K_Albedo.jpeg")
    _img(P / "Images" / "Textures" / "noise_pattern_4K.jpeg")
    _img(P / "Models" / "3D_Assets" / "Kitbash" / "Barrel_01" / "Textures" / "barrel_albedo.jpeg")


def _p(x):
    return str(x).replace("\\", "/") if x is not None else None


def _asset(a):
    return {"path": _p(a.path), "filename": a.filename, "rel_path": a.rel_path,
            "asset_type": a.asset_type, "sub_type": a.sub_type, "meta": asdict(a.meta),
            "has_json": a.has_json, "material_folder": a.material_folder,
            "preview_cache": _p(a.preview_cache)}


def _material(m):
    return {"path": _p(m.path), "name": m.name, "rel_path": m.rel_path, "source": m.source,
            "preview_path": _p(m.preview_path), "maps": [_asset(a) for a in m.maps],
            "meta": asdict(m.meta), "has_json": m.has_json, "preview_cache": _p(m.preview_cache),
            "is_complete": m.is_complete, "missing_maps": list(m.missing_maps)}


def python_dump(root: Path) -> dict:
    metadata.set_backpack_root(root)
    preview.set_backpack_root(root)
    tree = build_folder_tree(root, quixel_enabled=True)
    tm, ta = scanner.scan_folder_recursive(tree, root)
    fm, fa = scanner._scan_backpack_full(root / "ASSETS")
    return {"tree": {"materials": [_material(m) for m in tm], "assets": [_asset(a) for a in ta]},
            "full": {"materials": [_material(m) for m in fm], "assets": [_asset(a) for a in fa]}}


def rust_dump(root: Path) -> dict:
    out = subprocess.run(
        ["cargo", "run", "--release", "-q", "-p", "backpack-core", "--example", "dump_scan", "--", str(root)],
        cwd=REPO / "backpack-rs", capture_output=True, check=True)
    return json.loads(out.stdout.decode("utf-8"))


def diff(a, b, path="$", out=None):
    out = [] if out is None else out
    if type(a) is not type(b):
        out.append(f"{path}: python={a!r} rust={b!r}")
    elif isinstance(a, dict):
        for k in sorted(set(a) | set(b)):
            if k not in a or k not in b:
                out.append(f"{path}.{k}: only in {'rust' if k not in a else 'python'}")
            else:
                diff(a[k], b[k], f"{path}.{k}", out)
    elif isinstance(a, list):
        if len(a) != len(b):
            out.append(f"{path}: length python={len(a)} rust={len(b)}")
        for i, (x, y) in enumerate(zip(a, b)):
            diff(x, y, f"{path}[{i}]", out)
    elif a != b:
        out.append(f"{path}: python={a!r} rust={b!r}")
    return out


def main():
    if len(sys.argv) > 1:
        root = Path(sys.argv[1])
        tmp = None
    else:
        tmp = tempfile.TemporaryDirectory()
        root = Path(tmp.name) / "BACKPACK"
        build_library(root)
    py = python_dump(root)
    rs = rust_dump(root)
    problems = diff(py, rs)
    for section in ("tree", "full"):
        print(f"{section}: {len(py[section]['materials'])} materials, "
              f"{sum(len(m['maps']) for m in py[section]['materials'])} maps, "
              f"{len(py[section]['assets'])} loose assets")
    if problems:
        print(f"\n{len(problems)} difference(s):")
        for p in problems[:80]:
            print("  " + p)
        sys.exit(1)
    print("\nIDENTICAL — Python and Rust scans match field for field.")
    if tmp:
        tmp.cleanup()


if __name__ == "__main__":
    main()
