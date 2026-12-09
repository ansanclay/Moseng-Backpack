"""A local stand-in for GitHub's release routes, to try the updaters end to end
without publishing anything.

    python backpack-rs/tools/fake_github.py --port 8765 \
        ansanclay/Moseng-Backpack=backpack-rs/dist/v0.2.0 \
        ansanclay/Backpack-for-Houdini=D:/GIT/Moseng_Hassan/dist/v0.2.0

Each REPO=FOLDER serves FOLDER as that repo's latest release, tagged with the
folder's name (v0.2.0), its files as assets (with GitHub's sha256 digest):

    GET /repos/<repo>/releases/latest                  the release JSON
    GET /<repo>/releases/download/<tag>/<file>         a file

Then point the apps at it (only for that run):

    set BACKPACK_UPDATE_API=http://127.0.0.1:8765      Moseng's Backpack
    set HASSAN_UPDATE_API=http://127.0.0.1:8765        Moseng's Hassan (Houdini)
"""

import argparse
import hashlib
import http.server
import json
import urllib.parse
from pathlib import Path


def release(base: str, repo: str, folder: Path) -> dict:
    tag = folder.name
    assets = []
    for f in sorted(p for p in folder.iterdir() if p.is_file()):
        data = f.read_bytes()
        assets.append({
            "name": f.name,
            "size": len(data),
            "digest": "sha256:" + hashlib.sha256(data).hexdigest(),
            "browser_download_url": "%s/%s/releases/download/%s/%s" % (base, repo, tag, f.name),
        })
    notes = folder / "NOTES.md"
    return {
        "tag_name": tag,
        "name": tag,
        "draft": False,
        "prerelease": False,
        "body": notes.read_text(encoding="utf-8") if notes.is_file() else "A test release served by fake_github.py.",
        "html_url": "%s/%s/releases/tag/%s" % (base, repo, tag),
        "assets": assets,
    }


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--port", type=int, default=8765)
    ap.add_argument("repos", nargs="+", metavar="REPO=FOLDER")
    args = ap.parse_args()
    base = "http://127.0.0.1:%d" % args.port
    repos = {}
    for item in args.repos:
        repo, _, folder = item.partition("=")
        repos[repo.strip("/")] = Path(folder).resolve()

    class Handler(http.server.BaseHTTPRequestHandler):
        def send(self, status: int, body: bytes, kind: str = "application/json") -> None:
            self.send_response(status)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            path = urllib.parse.unquote(urllib.parse.urlparse(self.path).path)
            for repo, folder in repos.items():
                if path == "/repos/%s/releases/latest" % repo:
                    return self.send(200, json.dumps(release(base, repo, folder)).encode("utf-8"))
                prefix = "/%s/releases/download/%s/" % (repo, folder.name)
                if path.startswith(prefix):
                    f = folder / path[len(prefix):]
                    if f.parent == folder and f.is_file():
                        return self.send(200, f.read_bytes(), "application/octet-stream")
            self.send(404, b'{"message": "Not Found"}')

    server = http.server.ThreadingHTTPServer(("127.0.0.1", args.port), Handler)
    for repo, folder in repos.items():
        print("%s  %s  (%s)" % (repo, folder.name, folder))
    print("serving on %s" % base, flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
