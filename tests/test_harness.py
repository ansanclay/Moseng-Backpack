"""
Moseng Backpack 회귀 검증 하네스

사용법:
    pytest tests/test_harness.py -v
    성능 벤치마크만 따로: pytest tests/test_harness.py -v -k benchmark -s

이 하네스는 core/ 계층(Qt 비의존, 헤드리스로 테스트 가능한 부분)만 다룬다.
UI(ui/*.py)는 대상이 아니다.

── 실제 코드에 맞춘 수정 내역 (원본 하네스 대비) ──────────────────────────────
1. detect_sub_type 반환 문자열: "M" → 'metallic', "H" → 'displacement'
   (원본 하네스는 'metalness'/'height'를 기대했으나 실제 _KW 매핑이 위와 같음)
2. scan_backpack(root)의 root는 Materials/를 직접 포함하는 폴더를 기대한다.
   앱의 실제 디스크 구조(BACKPACK/ASSETS/Materials/...)에서는 ASSETS를 넘겨야
   하므로 모든 호출을 scan_backpack(<BACKPACK>/ "ASSETS") 로 수정.
3. scan_backpack은 Models/를 스캔하지 않는다(현행 동작 — Materials/Textures/
   Gobo/Other만). 모델 폴더 스캔은 앱이 실제로 쓰는 경로인
   build_folder_tree() + scan_folder_recursive(node, backpack_root)로 검증.
4. write_material_meta(folder, meta) 는 kwargs가 아니라 MaterialMeta dataclass를
   받는다. 사이드카 위치는 metadata 모듈의 전역 backpack_root가 미설정일 때
   레거시 경로(<folder>/.json/<name>_backpack.json)로 떨어진다 — 테스트 간
   오염 방지를 위해 autouse fixture로 전역 루트를 리셋한다.
──────────────────────────────────────────────────────────────────────────────
"""

import json
import os
import random
import string
import sys
import time
from pathlib import Path

import pytest
from PIL import Image

# ---------------------------------------------------------------------------
# IMPORT SECTION — 실제 코드 시그니처와 다르면 여기만 고칠 것
# ---------------------------------------------------------------------------
REPO_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(REPO_ROOT))

from backpack.core import map_detector          # noqa: E402
from backpack.core import metadata as meta_mod  # noqa: E402
from backpack.core import scanner               # noqa: E402
from backpack.core.folder_model import build_folder_tree  # noqa: E402
from backpack.core.metadata import MaterialMeta            # noqa: E402


@pytest.fixture(autouse=True)
def _reset_metadata_root():
    """metadata 모듈의 전역 backpack_root가 테스트 간에 새지 않도록 리셋.
    (미설정 상태 = 레거시 <folder>/.json/ 사이드카 경로 사용)"""
    old = meta_mod._backpack_root
    meta_mod._backpack_root = None
    yield
    meta_mod._backpack_root = old


# ---------------------------------------------------------------------------
# Fixtures: 합성 BACKPACK 라이브러리
# ---------------------------------------------------------------------------

def _make_png(path: Path, size=(64, 64), color=(120, 80, 200)):
    path.parent.mkdir(parents=True, exist_ok=True)
    Image.new("RGB", size, color).save(path)


@pytest.fixture()
def small_library(tmp_path: Path):
    """
    최소 구성 라이브러리 하나.
    Materials/Substance/Rock_Mossy/{albedo,normal,roughness}.png
    Materials/Substance/Rock_Cracked/{albedo,normal}.png   <- roughness 누락 (2-2 테스트용)
    Models/3D_Assets/Kitbash/Barrel_01/barrel.fbx
    """
    root = tmp_path / "BACKPACK"
    assets = root / "ASSETS"

    mat_complete = assets / "Materials" / "Substance" / "Rock_Mossy"
    _make_png(mat_complete / "Rock_Mossy_albedo.png")
    _make_png(mat_complete / "Rock_Mossy_normal.png")
    _make_png(mat_complete / "Rock_Mossy_roughness.png")

    mat_incomplete = assets / "Materials" / "Substance" / "Rock_Cracked"
    _make_png(mat_incomplete / "Rock_Cracked_albedo.png")
    _make_png(mat_incomplete / "Rock_Cracked_normal.png")

    model_dir = assets / "Models" / "3D_Assets" / "Kitbash" / "Barrel_01"
    model_dir.mkdir(parents=True, exist_ok=True)
    (model_dir / "barrel.fbx").write_bytes(b"FAKEFBX")

    loose_tex = assets / "Images" / "Textures"
    _make_png(loose_tex / "noise_pattern_4K.png")

    return root


@pytest.fixture()
def big_library(tmp_path: Path):
    """
    성능 벤치마크용: N개의 머티리얼 폴더를 생성.
    실제 5000+ 자산 시나리오를 흉내내되 테스트 실행 시간을 위해 기본은 축소값.
    환경변수 BACKPACK_BENCH_N 으로 자산 수 조절 가능 (기본 800 폴더 x 3맵 = 2400 파일).
    """
    n = int(os.environ.get("BACKPACK_BENCH_N", "800"))
    root = tmp_path / "BACKPACK"
    assets = root / "ASSETS" / "Materials" / "Bench"

    rng = random.Random(42)
    for i in range(n):
        name = f"Mat_{i:05d}_" + "".join(rng.choices(string.ascii_lowercase, k=5))
        mat_dir = assets / name
        _make_png(mat_dir / f"{name}_albedo.png", size=(8, 8))
        _make_png(mat_dir / f"{name}_normal.png", size=(8, 8))
        _make_png(mat_dir / f"{name}_roughness.png", size=(8, 8))

    return root, n


# ---------------------------------------------------------------------------
# 1. map_detector — PBR 서브타입 감지 정확성 (회귀 방지 핵심)
# ---------------------------------------------------------------------------

@pytest.mark.parametrize("stem,expected", [
    ("Rock_Mossy_albedo", "albedo"),
    ("Rock_Mossy_Normal", "normal"),
    ("Rock_Mossy_ROUGHNESS", "roughness"),
    ("Rock_Mossy_D", "albedo"),          # single-letter code, 마지막 파트만 매치
    ("Rock_Mossy_N", "normal"),
    ("Rock_Mossy_R", "roughness"),
    ("Rock_Mossy_M", "metallic"),        # 실제 코드: 'metallic' (metalness 아님)
    ("Rock_Mossy_H", "displacement"),    # 실제 코드: 'displacement' (height 아님)
    ("Rock_Mossy_albedo_4K", "albedo"),  # 해상도 접미사 스트립
    ("Rock_Mossy_normal_VAR1", "normal"),
    ("Rock_Mossy_albedo_LOD0", "albedo"),
])
def test_map_detector_subtype(stem, expected):
    result = map_detector.detect_sub_type(stem)
    assert result == expected, f"{stem!r} -> {result!r}, expected {expected!r}"


def test_map_detector_single_letter_only_matches_final_part():
    """
    단일 문자 코드(D/N/R/M/H)는 마지막 파트로만 매치되어야 한다.
    예: 'Nathan_albedo' 같은 이름이 'N'(normal)으로 오탐되면 안 됨.
    """
    result = map_detector.detect_sub_type("Nathan_albedo")
    assert result == "albedo"


def test_group_into_materials(small_library):
    mat_dir = small_library / "ASSETS" / "Materials" / "Substance" / "Rock_Mossy"
    files = list(mat_dir.glob("*.png"))
    grouped = map_detector.group_into_materials(files)
    assert "Rock_Mossy" in grouped
    sub_types = set(grouped["Rock_Mossy"].keys())
    assert {"albedo", "normal", "roughness"}.issubset(sub_types)


# ---------------------------------------------------------------------------
# 2. scanner — 폴더 스캔 정확성
# ---------------------------------------------------------------------------

def test_scan_finds_complete_material(small_library):
    materials, assets = scanner.scan_backpack(small_library / "ASSETS")
    names = {m.name for m in materials}
    assert "Rock_Mossy" in names


def test_scan_finds_incomplete_material(small_library):
    """
    PBR 세트가 불완전해도(roughness 누락) 스캐너는 여전히 자산으로 인식해야 한다.
    (2-2 기능은 UI 경고 뱃지 추가일 뿐, 스캔 자체에서 자산을 숨기면 안 됨)
    """
    materials, assets = scanner.scan_backpack(small_library / "ASSETS")
    names = {m.name for m in materials}
    assert "Rock_Cracked" in names


def test_scan_finds_model_folder(small_library):
    """
    scan_backpack은 Models/를 커버하지 않는다(현행 동작). 모델 폴더는 앱이
    실제로 쓰는 경로(build_folder_tree + scan_folder_recursive)로 검증한다.
    """
    tree = build_folder_tree(small_library, quixel_enabled=False)

    def _find(node, disk_name):
        if node.disk_name == disk_name:
            return node
        for c in node.children:
            r = _find(c, disk_name)
            if r is not None:
                return r
        return None

    node = _find(tree, "3D_Assets")
    assert node is not None, "폴더 트리에 3D_Assets 노드가 없음"
    materials, assets = scanner.scan_folder_recursive(node, small_library)
    names = {m.name for m in materials}
    assert "Barrel_01" in names


def test_scan_skips_hidden_dirs(small_library):
    # .preview, .json 등은 스캔 결과에 자산으로 잡히면 안 된다
    hidden = small_library / "ASSETS" / "Materials" / "Substance" / ".preview"
    _make_png(hidden / "ghost_albedo.png")
    materials, assets = scanner.scan_backpack(small_library / "ASSETS")
    names = {m.name for m in materials}
    assert "ghost" not in names
    assert ".preview" not in names


# ---------------------------------------------------------------------------
# 3. metadata — 사이드카 읽기/쓰기 라운드트립
# ---------------------------------------------------------------------------

def test_metadata_roundtrip_material(small_library):
    mat_dir = small_library / "ASSETS" / "Materials" / "Substance" / "Rock_Mossy"
    meta_mod.write_material_meta(
        mat_dir,
        MaterialMeta(tags=["stone", "outdoor"], rating=4, notes="test note"),
    )
    loaded = meta_mod.read_material_meta(mat_dir)
    assert loaded.tags == ["stone", "outdoor"]
    assert loaded.rating == 4
    assert loaded.notes == "test note"

    # 사이드카 파일 위치 규약(전역 backpack_root 미설정 시 레거시 경로):
    # <folder>/.json/<folder_name>_backpack.json
    sidecar = mat_dir / ".json" / "Rock_Mossy_backpack.json"
    assert sidecar.exists()
    data = json.loads(sidecar.read_text(encoding="utf-8"))
    assert data.get("rating") == 4


def test_metadata_missing_returns_default(small_library):
    mat_dir = small_library / "ASSETS" / "Materials" / "Substance" / "Rock_Cracked"
    loaded = meta_mod.read_material_meta(mat_dir)
    assert loaded.rating in (0, None)
    assert loaded.tags in ([], None)


# ---------------------------------------------------------------------------
# 4. (업그레이드 이후 적용) 인덱스 캐시 일관성
#    — 1-1 SQLite 인덱스 작업이 들어간 뒤에만 skip 해제
# ---------------------------------------------------------------------------

def test_index_matches_full_scan(small_library):
    from backpack.core import index as index_mod  # noqa: E402

    full_materials, full_assets = scanner.scan_backpack(small_library / "ASSETS")
    index_mod.build_index(small_library)
    indexed_materials, indexed_assets = index_mod.load_from_index(small_library)

    full_names = sorted(m.name for m in full_materials)
    indexed_names = sorted(m.name for m in indexed_materials)
    assert full_names == indexed_names


def test_index_incremental_skips_unchanged(small_library):
    """
    두 번째 스캔은 mtime이 안 바뀐 폴더를 재귀 진입하지 않아야 한다.
    os.scandir 호출 횟수를 monkeypatch로 세어 검증.
    """
    from backpack.core import index as index_mod  # noqa: E402

    index_mod.build_index(small_library)

    call_count = {"n": 0}
    real_scandir = os.scandir

    def counting_scandir(path):
        call_count["n"] += 1
        return real_scandir(path)

    import unittest.mock as mock
    with mock.patch("os.scandir", side_effect=counting_scandir):
        index_mod.build_index(small_library)  # 두 번째 실행, 변경 없음

    # 변경이 없으므로 최상위 카테고리 폴더 수준의 stat 확인 정도만 발생해야 함
    # (정확한 임계값은 실제 구현에 맞춰 조정)
    assert call_count["n"] < 5, f"증분 스캔인데 {call_count['n']}회 재귀 진입함"


# ---------------------------------------------------------------------------
# 5. 성능 벤치마크 (pytest -k benchmark -s 로 실행 — 시간 걸림 주의)
# ---------------------------------------------------------------------------

def test_benchmark_full_scan_baseline(big_library, capsys):
    root, n = big_library
    start = time.perf_counter()
    materials, assets = scanner.scan_backpack(root / "ASSETS")
    elapsed = time.perf_counter() - start

    with capsys.disabled():
        print(f"\n[benchmark] full scan: {n} materials in {elapsed:.3f}s "
              f"({elapsed / max(n, 1) * 1000:.3f} ms/asset)")

    assert len(materials) == n


def test_benchmark_second_scan_is_faster(big_library, capsys):
    from backpack.core import index as index_mod  # noqa: E402

    root, n = big_library

    t0 = time.perf_counter()
    index_mod.build_index(root)
    first = time.perf_counter() - t0

    t0 = time.perf_counter()
    index_mod.build_index(root)  # 변경 없음 -> 증분
    second = time.perf_counter() - t0

    with capsys.disabled():
        print(f"\n[benchmark] first={first:.3f}s second={second:.3f}s "
              f"speedup={first / max(second, 1e-6):.1f}x")

    assert second < first * 0.3, "두 번째(증분) 스캔이 충분히 빠르지 않음"


# ---------------------------------------------------------------------------
# 6. (2-2) PBR 완전성 체크 — 기능 구현 후 skip 해제
# ---------------------------------------------------------------------------

def test_material_completeness_flag(small_library):
    from backpack.core import scanner as sc  # noqa: E402

    materials, _ = sc.scan_backpack(small_library / "ASSETS")
    by_name = {m.name: m for m in materials}
    assert by_name["Rock_Mossy"].is_complete is True
    assert by_name["Rock_Cracked"].is_complete is False
    assert "roughness" in by_name["Rock_Cracked"].missing_maps

    # 인덱스에서 다시 읽어도 완전성 플래그가 보존되어야 한다 (payload 왕복)
    from backpack.core import index as index_mod
    indexed, _ = index_mod.load_from_index(small_library)
    by_name2 = {m.name: m for m in indexed}
    assert by_name2["Rock_Cracked"].is_complete is False
    assert "roughness" in by_name2["Rock_Cracked"].missing_maps


def test_model_folders_never_flagged_incomplete(small_library):
    """모델 폴더(ScannedMaterial 재사용)는 PBR 세트가 아니므로 절대
    incomplete로 표시되면 안 된다."""
    from backpack.core.folder_model import build_folder_tree as _bft

    tree = _bft(small_library, quixel_enabled=False)

    def _find(node, disk_name):
        if node.disk_name == disk_name:
            return node
        for c in node.children:
            r = _find(c, disk_name)
            if r is not None:
                return r
        return None

    node = _find(tree, "3D_Assets")
    materials, _ = scanner.scan_folder_recursive(node, small_library)
    barrel = next(m for m in materials if m.name == "Barrel_01")
    assert barrel.is_complete is True
    assert barrel.missing_maps == []


# ---------------------------------------------------------------------------
# 7. (2-1) 지오메트리 캐시 프로브 / 시퀀스 / 프리뷰 카드
# ---------------------------------------------------------------------------

def test_geo_cache_detection():
    from backpack.core import geo_probe as gp
    assert gp.is_geo_cache("fire.1001.bgeo.sc")
    assert gp.is_geo_cache("smoke.vdb")
    assert gp.is_geo_cache("points.bgeo")
    assert gp.is_geo_cache("mesh.geo")
    assert not gp.is_geo_cache("albedo.png")
    assert not gp.is_geo_cache("scene.hip")
    # 이중 확장자는 긴 것 우선 매치
    assert gp.cache_suffix("fire.1001.bgeo.sc") == ".bgeo.sc"
    assert gp.cache_suffix("smoke.vdb") == ".vdb"


def test_geo_sequence_detection(tmp_path):
    from backpack.core import geo_probe as gp
    for f in range(1001, 1011):
        (tmp_path / f"fire.{f}.bgeo.sc").write_bytes(b"x")
    (tmp_path / "unrelated.bgeo.sc").write_bytes(b"x")

    seq = gp.detect_sequence(tmp_path / "fire.1003.bgeo.sc")
    assert seq is not None
    assert (seq.start, seq.end, seq.count) == (1001, 1010, 10)
    assert seq.summary() == "1001-1010 (10 frames)"
    # 대표 프레임은 중간 프레임
    assert seq.representative.name == "fire.1006.bgeo.sc"
    # 단일 파일은 시퀀스가 아니다
    assert gp.detect_sequence(tmp_path / "unrelated.bgeo.sc") is None


def test_geo_text_probe_counts(tmp_path):
    from backpack.core import geo_probe as gp
    geo = tmp_path / "box.geo"
    geo.write_text('["fileversion","20.5.b","pointcount",8,"primitivecount",6,'
                   '"attributes",[]]', encoding="utf-8")
    info = gp.probe(geo)
    assert info.point_count == 8
    assert info.prim_count == 6


def test_vdb_probe_graceful(tmp_path):
    from backpack.core import geo_probe as gp
    # 매직 + 파일버전(222) + 라이브러리 버전(8.1)만 있는 최소 헤더 → 그 이후는
    # 잘려 있어도 파싱이 죽지 않고 확보한 필드는 유지해야 한다.
    import struct
    vdb = tmp_path / "smoke.vdb"
    vdb.write_bytes(b"\x20BDV\x00\x00\x00\x00" + struct.pack("<III", 222, 8, 1))
    info = gp.probe(vdb)
    assert info.vdb_file_version == 222
    assert info.vdb_lib_version == "8.1"
    # 쓰레기 파일 → 예외 없이 기본 정보만
    junk = tmp_path / "junk.vdb"
    junk.write_bytes(b"NOT A VDB FILE")
    info2 = gp.probe(junk)
    assert info2.vdb_file_version is None


def test_geo_preview_card_and_sequence_representative(tmp_path):
    """카드 프리뷰가 512px JPEG로 생성되고, 시퀀스 멤버는 모두 대표 프레임의
    프리뷰 하나로 귀결되어야 한다 (프레임당 카드 생성 금지)."""
    from PIL import Image as PILImage
    from backpack.core import preview as pv

    for f in range(1001, 1006):
        (tmp_path / f"fire.{f}.bgeo.sc").write_bytes(b"x" * 64)

    p1 = pv.ensure_preview(tmp_path / "fire.1001.bgeo.sc")
    p2 = pv.ensure_preview(tmp_path / "fire.1005.bgeo.sc")
    assert p1 is not None and p1.exists()
    assert p1 == p2, "시퀀스 멤버는 같은 대표 프리뷰를 공유해야 함"
    assert "1003" in p1.name, "대표 프레임(중간)이 썸네일 대상이어야 함"

    img = PILImage.open(p1)
    assert img.size == (512, 512)

    # 생성된 프리뷰는 .preview/ 캐시 폴더에 있고, 프레임 수만큼 늘어나지 않는다
    cards = list((tmp_path / ".preview").glob("*.jpg"))
    assert len(cards) == 1


def test_geo_pointcloud_render(tmp_path):
    """단순 'tuples' 인코딩의 ASCII .geo → 포인트 클라우드 렌더가 성공해야 한다."""
    import json as _json
    from backpack.core import geo_probe as gp

    pts = [[x * 0.1, (x % 7) * 0.2, (x % 3) * 0.3] for x in range(200)]
    doc = ["fileversion", "20.5", "pointcount", len(pts),
           "attributes", ["pointattributes", [
               [["scope", "public", "type", "numeric", "name", "P"],
                ["size", 3, "storage", "fpreal32",
                 "values", ["size", 3, "storage", "fpreal32", "tuples", pts]]],
           ]]]
    geo = tmp_path / "cloud.geo"
    geo.write_text(_json.dumps(doc), encoding="utf-8")

    loaded = gp.load_geo_points(geo)
    assert loaded is not None
    points, bbox = loaded
    assert len(points) == 200

    out = tmp_path / "cloud_preview.jpg"
    ok = gp.generate_geo_preview(geo, out)
    assert ok and out.exists()


if __name__ == "__main__":
    sys.exit(pytest.main([__file__, "-v"]))
