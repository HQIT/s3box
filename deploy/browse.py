#!/usr/bin/env python3
"""只读查看 s3box 数据目录。不提供上传、删除。"""
import argparse
import html
import mimetypes
import urllib.parse
from datetime import datetime
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

IMAGES = {".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".svg"}
TEXT = {".txt", ".json", ".xml", ".csv", ".log", ".md", ".yml", ".yaml"}
VERSION = "0.1.0"
COPYRIGHT = "© 2026 HQIT（上海华泉信息科技有限公司）"


def resolve(root: Path, raw: str) -> Path | None:
    rel = urllib.parse.unquote(raw).lstrip("/")
    path = (root / rel).resolve()
    root = root.resolve()
    if path != root and root not in path.parents:
        return None
    return path


def page(title, body):
    return f"""<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<title>{html.escape(title)}</title>
<style>
body {{ margin: 0; background: #fff; font: 14px/1.5 "PingFang SC", "Microsoft YaHei", sans-serif; color: #183560; }}
.mast, main, footer {{ box-sizing: border-box; max-width: 960px; margin: 0 auto; padding: 0 24px; }}
.mast {{ display: flex; align-items: baseline; gap: 12px; padding-top: 20px; padding-bottom: 12px; border-bottom: 1px solid #e6ebf2; }}
h1 {{ margin: 0; font-size: 20px; line-height: 28px; font-weight: 700; }}
.ver {{ font-size: 13px; line-height: 20px; color: #5a6b82; }}
main {{ padding-top: 16px; padding-bottom: 24px; }}
footer {{ padding-top: 12px; padding-bottom: 20px; border-top: 1px solid #e6ebf2; font-size: 12px; line-height: 18px; color: #5a6b82; }}
a {{ color: #2f6fbd; text-decoration: none; }}
a:hover {{ text-decoration: underline; }}
table {{ border-collapse: collapse; width: 100%; }}
td, th {{ text-align: left; padding: 6px 10px; border-bottom: 1px solid #e6ebf2; font-weight: 400; }}
img {{ max-width: min(960px, 100%); height: auto; background: #f4f7fb; }}
pre {{ white-space: pre-wrap; word-break: break-word; background: #f4f7fb; padding: 12px; }}
</style>
</head>
<body>
<header class="mast"><h1>s3box</h1><span class="ver">v{VERSION}</span></header>
<main>
{body}
</main>
<footer>{COPYRIGHT}</footer>
</body>
</html>
"""


class Handler(BaseHTTPRequestHandler):
    root: Path = Path(".")

    def do_GET(self):
        parsed = urllib.parse.urlparse(self.path)
        qs = urllib.parse.parse_qs(parsed.query)
        path = resolve(self.root, parsed.path)
        if path is None or not path.exists():
            self.send_error(404)
            return
        if path.is_dir():
            self._list(path)
            return
        if path.suffix.lower() in IMAGES and "raw" not in qs:
            self._preview_image(path)
            return
        if path.suffix.lower() in TEXT and path.stat().st_size <= 262144 and "raw" not in qs:
            self._preview_text(path)
            return
        self._file(path)

    def _rel(self, path: Path) -> str:
        rel = path.resolve().relative_to(self.root.resolve()).as_posix()
        return "" if rel == "." else rel

    def _href(self, path: Path, raw=False) -> str:
        rel = self._rel(path)
        url = "/" + urllib.parse.quote(rel)
        return url + ("?raw=1" if raw else "")

    def _crumbs(self, path: Path) -> str:
        parts = ['<a href="/">文件</a>']
        rel = self._rel(path)
        acc = Path()
        if rel:
            for name in rel.split("/"):
                acc = acc / name
                parts.append(f'<a href="{self._href(self.root / acc)}">{html.escape(name)}</a>')
        return " / ".join(parts)

    def _html(self, title, body, status=200):
        data = page(title, body).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def _list(self, path: Path):
        rows = []
        parent = path.parent if path.resolve() != self.root.resolve() else None
        if parent is not None:
            rows.append(f'<tr><td><a href="{self._href(parent)}">..</a></td><td></td><td></td></tr>')
        entries = sorted(path.iterdir(), key=lambda p: (not p.is_dir(), p.name.lower()))
        for entry in entries:
            if entry.name.startswith("."):
                continue
            kind = "目录" if entry.is_dir() else "文件"
            size = "" if entry.is_dir() else str(entry.stat().st_size)
            rows.append(
                f'<tr><td><a href="{self._href(entry)}">{html.escape(entry.name)}</a></td>'
                f"<td>{kind}</td><td>{size}</td></tr>"
            )
        body = self._crumbs(path) + "<table><tr><th>名称</th><th>类型</th><th>大小</th></tr>" + "".join(rows) + "</table>"
        if len(rows) == (1 if parent is not None else 0):
            body += "<p>这个目录是空的。</p>"
        self._html("s3box 文件", body)

    def _preview_image(self, path: Path):
        body = (
            f"<p>{self._crumbs(path)}</p>"
            f'<p><img src="{self._href(path, raw=True)}" alt=""></p>'
            f'<p><a href="{self._href(path, raw=True)}">下载</a></p>'
        )
        self._html(path.name, body)

    def _preview_text(self, path: Path):
        text = path.read_text(encoding="utf-8", errors="replace")
        body = (
            f"<p>{self._crumbs(path)}</p><pre>{html.escape(text)}</pre>"
            f'<p><a href="{self._href(path, raw=True)}">下载</a></p>'
        )
        self._html(path.name, body)

    def _file(self, path: Path):
        data = path.read_bytes()
        mime = mimetypes.guess_type(path.name)[0] or "application/octet-stream"
        self.send_response(200)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Content-Disposition", f'inline; filename="{path.name}"')
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, fmt, *args):
        print("%s - %s" % (self.address_string(), fmt % args))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", default="./data")
    parser.add_argument("--bind", default="0.0.0.0:9011")
    args = parser.parse_args()
    root = Path(args.root)
    root.mkdir(parents=True, exist_ok=True)
    host, port = args.bind.rsplit(":", 1)
    Handler.root = root
    ThreadingHTTPServer((host, int(port)), Handler).serve_forever()


if __name__ == "__main__":
    main()
