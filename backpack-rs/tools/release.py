"""Build a Moseng's Backpack release: the portable exe, the setup that installs
it into Program Files, and their SHA256SUMS.txt, named as the app's updater
expects them (backpack-core/src/update.rs). Run on Linux it builds the Linux
files instead: the bare binary the updater swaps in
(MosengBackpack-<version>-linux-x64) and a tarball with it, the icon, the
.desktop file and install.sh (MosengBackpack-<version>-linux-x64.tar.gz).

    python backpack-rs/tools/release.py               # → backpack-rs/dist/v<version>/
    python backpack-rs/tools/release.py --publish     # … then gh release create

The version is backpack-app's Cargo.toml version; the release is tagged
v<version>. Steps for a release:

  1. bump `version` in crates/backpack-app/Cargo.toml, commit
  2. git tag -a v<version> -m "Moseng's Backpack <version>" ; git push origin <branch> v<version>
  3. python backpack-rs/tools/release.py --publish   (needs the GitHub CLI, `gh auth login`)

The exe is built into target/dist-build so a running Backpack (target/release)
doesn't block it. The setup is compiled by Inno Setup 6 from
installer/MosengBackpack.iss (`winget install JRSoftware.InnoSetup`; ISCC is
looked for in its usual folders, or set INNO_ISCC). --publish refuses unless
the tag exists locally and on origin and points at HEAD; it never pushes.

Windows and Linux are built on their own machines into the same tag:
whichever publishes first creates the release, the other adds its files.
SHA256SUMS.txt lists every release file present in dist/v<version>/ and is
replaced on each publish, so build the second platform with the first one's
files in that folder (or download them from the release into it first).
"""

import argparse
import hashlib
import os
import re
import io
import shutil
import subprocess
import sys
import tarfile
import time
from pathlib import Path

RS = Path(__file__).resolve().parents[1]
REPO = "ansanclay/Moseng-Backpack"
VERSION = re.compile(r"^\d+\.\d+\.\d+(-[0-9A-Za-z]+(\.[0-9A-Za-z]+)*)?$")


def app_version() -> str:
    text = (RS / "crates" / "backpack-app" / "Cargo.toml").read_text(encoding="utf-8")
    package = text.split("[package]", 1)[1].split("\n[", 1)[0]
    m = re.search(r'^version\s*=\s*"([^"]+)"', package, re.M)
    if not m or not VERSION.match(m.group(1)):
        sys.exit("backpack-app's Cargo.toml has no MAJOR.MINOR.PATCH version")
    return m.group(1)


def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def release_files(folder: Path, version: str) -> list:
    """Every platform's release files already in `folder`."""
    names = ["MosengBackpack-%s-windows-x64.exe", "MosengBackpack-%s-setup.exe",
             "MosengBackpack-%s-linux-x64", "MosengBackpack-%s-linux-x64.tar.gz"]
    return [folder / (n % version) for n in names if (folder / (n % version)).is_file()]


def write_sums(folder: Path, files) -> Path:
    sums = folder / "SHA256SUMS.txt"
    sums.write_text("".join("%s  %s\n" % (sha256(f), f.name) for f in files), encoding="ascii", newline="\n")
    return sums


def build_tarball(version: str, binary: Path, out: Path) -> Path:
    """moseng-backpack + icon + .desktop + install.sh in one folder."""
    top = "MosengBackpack-%s-linux-x64" % version
    tar_path = out / (top + ".tar.gz")
    linux = RS / "installer" / "linux"

    def add(tar, name: str, data: bytes, mode: int) -> None:
        info = tarfile.TarInfo("%s/%s" % (top, name))
        info.size, info.mode, info.mtime = len(data), mode, int(time.time())
        tar.addfile(info, io.BytesIO(data))

    def text(path: Path) -> bytes:
        return path.read_bytes().replace(b"\r\n", b"\n")  # a Windows checkout has CRLF

    with tarfile.open(tar_path, "w:gz") as tar:
        add(tar, "moseng-backpack", binary.read_bytes(), 0o755)
        add(tar, "moseng-backpack.png", (RS / "crates" / "backpack-app" / "assets" / "icon.png").read_bytes(), 0o644)
        add(tar, "moseng-backpack.desktop", text(linux / "moseng-backpack.desktop"), 0o644)
        add(tar, "install.sh", text(linux / "install.sh"), 0o755)
    return tar_path


def iscc() -> Path:
    """Inno Setup's command-line compiler."""
    env = os.environ.get
    candidates = [env("INNO_ISCC"), shutil.which("ISCC")] + [
        os.path.join(root, "Inno Setup 6", "ISCC.exe")
        for root in (os.path.join(env("LOCALAPPDATA", ""), "Programs"), env("ProgramFiles(x86)"), env("ProgramFiles"))
        if root
    ]
    for c in candidates:
        if c and Path(c).is_file():
            return Path(c)
    sys.exit("Inno Setup 6 is missing: winget install JRSoftware.InnoSetup (or set INNO_ISCC)")


def build_setup(version: str, exe: Path, out: Path) -> Path:
    subprocess.run([str(iscc()), "/Q", "/DAppVersion=" + version, "/DAppExe=" + str(exe), "/O" + str(out),
                    str(RS / "installer" / "MosengBackpack.iss")], check=True)
    setup = out / ("MosengBackpack-%s-setup.exe" % version)
    if not setup.is_file():
        sys.exit("%s is missing" % setup)
    return setup


def git(*args: str) -> str:
    return subprocess.run(["git", *args], cwd=RS, check=True, capture_output=True, text=True).stdout.strip()


def check_tag(tag: str) -> None:
    if not git("tag", "-l", tag):
        sys.exit("tag %s doesn't exist: git tag -a %s -m \"…\"" % (tag, tag))
    if git("rev-list", "-n", "1", tag) != git("rev-parse", "HEAD"):
        sys.exit("tag %s isn't HEAD: check out the tagged commit to build it" % tag)
    if not git("ls-remote", "--tags", "origin", "refs/tags/%s" % tag):
        sys.exit("tag %s isn't on origin: git push origin %s" % (tag, tag))


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--publish", action="store_true", help="create the GitHub release with gh")
    ap.add_argument("--notes", type=Path, help="release notes (Markdown); default: GitHub's generated notes")
    ap.add_argument("--skip-build", action="store_true", help="reuse target/dist-build's exe")
    args = ap.parse_args()

    version = app_version()
    tag = "v" + version
    if args.publish:
        check_tag(tag)
    target = RS / "target" / "dist-build"
    if not args.skip_build:
        subprocess.run(["cargo", "build", "--release", "-p", "backpack-app", "--target-dir", str(target)],
                       cwd=RS, check=True)
    linux = sys.platform.startswith("linux")
    built = target / "release" / ("backpack-app" if linux else "backpack-app.exe")
    if not built.is_file():
        sys.exit("%s is missing" % built)
    out = RS / "dist" / tag
    out.mkdir(parents=True, exist_ok=True)
    if linux:
        binary = out / ("MosengBackpack-%s-linux-x64" % version)
        shutil.copy2(built, binary)
        binary.chmod(0o755)
        files = [binary, build_tarball(version, binary, out)]
    else:
        exe = out / ("MosengBackpack-%s-windows-x64.exe" % version)
        shutil.copy2(built, exe)
        files = [exe, build_setup(version, exe, out)]
    sums = write_sums(out, release_files(out, version))
    print("%s\n%s" % ("\n".join(map(str, files)), sums.read_text(encoding="ascii")))

    if args.publish:
        exists = subprocess.run(["gh", "release", "view", tag, "--repo", REPO], capture_output=True).returncode == 0
        if exists:  # the other platform published first: add this one's files
            cmd = ["gh", "release", "upload", tag, *map(str, files), str(sums), "--repo", REPO, "--clobber"]
        else:
            cmd = ["gh", "release", "create", tag, *map(str, files), str(sums), "--repo", REPO, "--verify-tag",
                   "--title", "Moseng's Backpack %s" % version]
            cmd += ["--notes-file", str(args.notes)] if args.notes else ["--generate-notes"]
        subprocess.run(cmd, check=True)


if __name__ == "__main__":
    main()
