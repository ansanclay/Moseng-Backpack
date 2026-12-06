"""Cross-check the Refresh pipeline: run Python's sync_json_files +
sync_previews + clean_orphaned_previews on one copy of a synthetic library
and the Rust port (examples/sync_lib.rs) on an identical copy, then compare

  * every sidecar under JSON/ — paths and exact bytes,
  * the set of preview files under PREVIEWS/ (JPEG bytes differ by encoder),
  * the counts each side reports.

    python backpack-rs/tools/xcheck_sync.py
"""

import subprocess
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO))
sys.path.insert(0, str(Path(__file__).resolve().parent))

from xcheck_scan import build_library  # noqa: E402

from backpack.core import metadata, preview, scanner  # noqa: E402


def tree(root: Path, sub: str) -> dict:
    base = root / sub
    if not base.exists():
        return {}
    return {str(p.relative_to(base)).replace("\\", "/"): p.read_bytes()
            for p in sorted(base.rglob("*")) if p.is_file()}


def main():
    with tempfile.TemporaryDirectory() as tmp:
        a = Path(tmp) / "py" / "BACKPACK"
        b = Path(tmp) / "rs" / "BACKPACK"
        build_library(a)
        build_library(b)
        # A stale preview and an orphaned sidecar for the cleanup passes.
        for r in (a, b):
            stale = r / "cache" / "PREVIEWS" / "Images" / "Textures" / "deleted_file.jpeg"
            stale.parent.mkdir(parents=True, exist_ok=True)
            stale.write_bytes(b"\xff\xd8\xff")
            orphan = r / "cache" / "JSON" / "Images" / "Textures" / "gone.json"
            orphan.write_text("{}", encoding="utf-8")

        metadata.set_backpack_root(a)
        preview.set_backpack_root(a)
        created, removed = scanner.sync_json_files(a)
        previews = preview.sync_previews(a)
        orphans = preview.clean_orphaned_previews(a)
        py_counts = (created, removed, previews, orphans)

        out = subprocess.run(
            ["cargo", "run", "--release", "-q", "-p", "backpack-core", "--example", "sync_lib", "--", str(b)],
            cwd=REPO / "backpack-rs", capture_output=True, check=True)
        rs_counts = tuple(int(x) for x in out.stdout.split())

        ja, jb = tree(a, "cache/JSON"), tree(b, "cache/JSON")
        pa, pb = tree(a, "cache/PREVIEWS"), tree(b, "cache/PREVIEWS")
        problems = []
        for k in sorted(set(ja) | set(jb)):
            if k not in ja or k not in jb:
                problems.append(f"JSON/{k}: only in {'rust' if k not in ja else 'python'}")
            elif ja[k] != jb[k]:
                problems.append(f"JSON/{k}: bytes differ\n    py={ja[k][:120]!r}\n    rs={jb[k][:120]!r}")
        for k in sorted(set(pa) ^ set(pb)):
            problems.append(f"PREVIEWS/{k}: only in {'rust' if k not in pa else 'python'}")

        print(f"python  created={py_counts[0]} removed={py_counts[1]} previews={py_counts[2]} orphans={py_counts[3]}")
        print(f"rust    created={rs_counts[0]} removed={rs_counts[1]} previews={rs_counts[2]} orphans={rs_counts[3]}")
        print(f"sidecars: {len(ja)} python / {len(jb)} rust;  previews: {len(pa)} python / {len(pb)} rust")
        if py_counts != rs_counts:
            problems.append(f"counts differ: python={py_counts} rust={rs_counts}")
        if problems:
            print(f"\n{len(problems)} difference(s):")
            for p in problems[:60]:
                print("  " + p)
            sys.exit(1)
        print("\nIDENTICAL — sidecars byte-for-byte, same preview files, same counts.")


if __name__ == "__main__":
    main()
