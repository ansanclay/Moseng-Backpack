"""Cross-check the Synapse graph: build it with the Python SynapseView
(headless Qt) and with the Rust port (examples/dump_graph.rs) from the same
folder, then compare nodes (label, kind, path), edges and caps exactly —
both with the default item cap and with "Show all connections".

    python backpack-rs/tools/xcheck_graph.py                      # synthetic library
    python backpack-rs/tools/xcheck_graph.py D:/BACKPACK [folder]  # an existing library
"""

import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO))
sys.path.insert(0, str(Path(__file__).resolve().parent))

from PySide6.QtWidgets import QApplication  # noqa: E402

from backpack.core import metadata, preview, scanner  # noqa: E402
from backpack.core.folder_model import build_folder_tree  # noqa: E402
from backpack.ui.synapse_view import SynapseView  # noqa: E402
from xcheck_scan import build_library  # noqa: E402


def _p(x):
    return str(x).replace("\\", "/") if x is not None else None


def dump(view: SynapseView) -> dict:
    nodes = []
    for n in view._nodes:
        ref = n.ref if n.kind == "folder" else getattr(n.ref, "path", None)
        nodes.append([n.label, n.kind, _p(ref)])
    total, shown = view._truncated
    return {"nodes": nodes, "edges": [list(e) for e in view._edges], "total": total, "shown": shown,
            "folder_count": view._folder_count, "present": sorted(view._present_cats)}


def python_graph(root: Path, folder: str | None) -> dict:
    metadata.set_backpack_root(root)
    preview.set_backpack_root(root)
    tree = build_folder_tree(root, quixel_enabled=True)
    node = tree
    if folder:
        stack = [tree]
        node = None
        while stack:
            n = stack.pop()
            if n.disk_path == Path(folder):
                node = n
                break
            stack.extend(n.children)
        assert node is not None, "folder is not a library tree node"
    mats, assets = scanner.scan_folder_recursive(node, root)
    view = SynapseView()
    view.build(mats, assets)
    capped = dump(view)
    view._show_all = True
    view._rebuild()
    return {"capped": capped, "all": dump(view)}


def rust_graph(root: Path, folder: str | None) -> dict:
    cmd = ["cargo", "run", "--release", "-q", "-p", "backpack-core", "--example", "dump_graph", "--", str(root)]
    if folder:
        cmd.append(folder)
    out = subprocess.run(cmd, cwd=REPO / "backpack-rs", capture_output=True, check=True)
    return json.loads(out.stdout.decode("utf-8"))


def main():
    app = QApplication.instance() or QApplication(sys.argv[:1])  # noqa: F841
    tmp = None
    if len(sys.argv) > 1:
        root = Path(sys.argv[1])
        folder = sys.argv[2] if len(sys.argv) > 2 else None
    else:
        tmp = tempfile.TemporaryDirectory()
        root = Path(tmp.name) / "BACKPACK"
        build_library(root)
        folder = None
    py, rs = python_graph(root, folder), rust_graph(root, folder)
    problems = []
    for mode in ("capped", "all"):
        a, b = py[mode], rs[mode]
        print(f"{mode:6}: {len(a['nodes'])} nodes, {len(a['edges'])} edges, items {a['shown']}/{a['total']}, "
              f"folders {a['folder_count']}, categories {a['present']}")
        for key in ("total", "shown", "folder_count", "present"):
            if a[key] != b[key]:
                problems.append(f"{mode}.{key}: python={a[key]} rust={b[key]}")
        if len(a["nodes"]) != len(b["nodes"]):
            problems.append(f"{mode}.nodes: python={len(a['nodes'])} rust={len(b['nodes'])}")
        for i, (x, y) in enumerate(zip(a["nodes"], b["nodes"])):
            if x != y:
                problems.append(f"{mode}.nodes[{i}]: python={x} rust={y}")
                break
        if a["edges"] != b["edges"]:
            first = next((i for i, (x, y) in enumerate(zip(a["edges"], b["edges"])) if x != y), None)
            problems.append(f"{mode}.edges differ (python {len(a['edges'])}, rust {len(b['edges'])}, first diff at {first})")
    if tmp:
        tmp.cleanup()
    if problems:
        print(f"\n{len(problems)} difference(s):")
        for p in problems:
            print("  " + p)
        sys.exit(1)
    print("\nIDENTICAL — same nodes, edges and caps as the Python Synapse view.")


if __name__ == "__main__":
    main()
