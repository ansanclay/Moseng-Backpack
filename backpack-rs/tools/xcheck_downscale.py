"""Cross-check "Copy as half resolution": run Python's downscale_material and
the Rust port (examples/downscale_dir.rs) on twin folders and compare the
files created (names and pixel sizes) and the files left alone.

    python backpack-rs/tools/xcheck_downscale.py
"""

import json
import subprocess
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO))

from PIL import Image  # noqa: E402

from backpack.core.downscale import downscale_material, get_available_resolutions  # noqa: E402


def build(folder: Path):
    folder.mkdir(parents=True)
    Image.new("RGB", (4096, 4096), (200, 30, 30)).save(folder / "rock_4K_Albedo.jpg")
    Image.new("RGB", (4096, 2048), (128, 128, 255)).save(folder / "rock_4K_Normal.png")
    Image.new("L", (4096, 4096), 90).save(folder / "rock_4K_Roughness.png")
    Image.new("RGB", (3000, 1000), (9, 9, 9)).save(folder / "rock_4K_AO.tga")          # → PNG
    Image.new("RGB", (4096, 4096), (1, 2, 3)).save(folder / "rock_4K_Height.tif")
    Image.new("RGB", (512, 512), (5, 5, 5)).save(folder / "rock_4K_Preview.jpg")      # skipped: preview
    Image.new("RGB", (1024, 1024), (5, 5, 5)).save(folder / "rock_1K_Albedo.jpg")    # below target
    Image.new("RGB", (4096, 4096), (5, 5, 5)).save(folder / "untagged_Albedo.jpg")   # no tag
    Image.new("RGB", (1500, 1500), (5, 5, 5)).save(folder / "small_4K_Mask.png")     # already small for 2K


def snapshot(folder: Path) -> dict:
    return {p.name: Image.open(p).size for p in sorted(folder.iterdir()) if p.is_file()}


def main():
    with tempfile.TemporaryDirectory() as tmp:
        a, b = Path(tmp) / "py", Path(tmp) / "rs"
        build(a)
        build(b)
        print("available:", get_available_resolutions(a))
        created, errors = downscale_material(a, "2K")
        out = subprocess.run(
            ["cargo", "run", "--release", "-q", "-p", "backpack-core", "--example", "downscale_dir", "--", str(b), "2K"],
            cwd=REPO / "backpack-rs", capture_output=True, check=True)
        rs = json.loads(out.stdout)
        sa, sb = snapshot(a), snapshot(b)
        print(f"python created {created}, errors {len(errors)}; rust created {len(rs['created'])}, errors {rs['errors']}")
        problems = [f"{k}: python={sa.get(k)} rust={sb.get(k)}" for k in sorted(set(sa) | set(sb)) if sa.get(k) != sb.get(k)]
        if created != len(rs["created"]) or len(errors) != rs["errors"]:
            problems.append("counts differ")
        if problems:
            print(f"\n{len(problems)} difference(s):")
            for p in problems:
                print("  " + p)
            sys.exit(1)
        print("\nIDENTICAL — same files created with the same pixel sizes:")
        for name, size in sb.items():
            print(f"  {name:28} {size}")


if __name__ == "__main__":
    main()
