#!/usr/bin/env python3
"""静态预览：不编译 Rust，直接把 assets 映射成 HTTP，用于视觉迭代与截图。"""
import json
import os
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlparse, parse_qs

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', 'crates', 'pandadesk-server', 'assets')
PORT = int(sys.argv[1]) if len(sys.argv) > 1 else 7791

ROUTES = {
    '/': ('index.html', 'text/html; charset=utf-8'),
    '/index.html': ('index.html', 'text/html; charset=utf-8'),
    '/app.js': ('app.js', 'text/javascript; charset=utf-8'),
    '/style.css': ('style.css', 'text/css; charset=utf-8'),
    '/ui-shell.js': ('ui-shell.js', 'text/javascript; charset=utf-8'),
    '/ui-shell.css': ('ui-shell.css', 'text/css; charset=utf-8'),
    '/wallpaper': ('wallpaper.jpg', 'image/jpeg'),
    '/wallpaper.jpg': ('wallpaper.jpg', 'image/jpeg'),
}

MOCK_ENV = {
    "hostname": "pandadesk-xvfb",
    "kernel": "Linux 6.8.0-45-generic",
    "os": "Ubuntu 24.04.1 LTS",
    "arch": "x86_64",
    "cpu_model": "Intel Xeon Platinum 8375C",
    "cpu_cores": 8,
    "cpu_threads": 16,
    "cpu_mhz": 2900,
    "gpu": [{"name": "llvmpipe (LLVM 18.1.8, 256 bits)", "vendor": "Mesa"}],
    "gpu_summary": "llvmpipe (LLVM 18.1.8, 256 bits)",
    "mem_total": 16777216000,
    "mem_available": 9876543210,
    "disk_total": 107374182400,
    "disk_free": 64424509440,
    "timezone": "Asia/Shanghai",
    "ip": "203.0.113.8",
    "uptime_secs": 12345,
    "product_model": "PandaDesk Cloud",
    "chip_name": "Virtual Apple Silicon",
    "serial": "PDK-2026-0001",
}


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def _json(self, status, obj):
        body = json.dumps(obj).encode('utf-8')
        self.send_response(status)
        self.send_header('content-type', 'application/json')
        self.send_header('content-length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        parsed = urlparse(self.path)
        path = parsed.path
        if path == '/api/env':
            self._json(200, MOCK_ENV)
            return
        if path == '/api/auth/verify':
            q = parse_qs(parsed.query)
            ok = bool(q.get('token'))
            self._json(200, {"ok": ok})
            return
        if path in ROUTES:
            name, ctype = ROUTES[path]
        elif path.startswith('/icons/'):
            name, ctype = 'icons/%s.png' % path[len('/icons/'):], 'image/png'
        elif path.startswith('/fonts/'):
            name, ctype = 'fonts/inter-%s.woff2' % path[len('/fonts/'):], 'font/woff2'
        elif path.startswith('/api/'):
            self._json(200, {})
            return
        else:
            self.send_response(404)
            self.end_headers()
            return
        full = os.path.join(ROOT, name)
        if not os.path.exists(full):
            self.send_response(404)
            self.end_headers()
            return
        data = open(full, 'rb').read()
        self.send_response(200)
        self.send_header('content-type', ctype)
        self.send_header('cache-control', 'no-store')
        self.send_header('content-length', str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_POST(self):
        path = urlparse(self.path).path
        length = int(self.headers.get('content-length', 0) or 0)
        raw = self.rfile.read(length)
        try:
            payload = json.loads(raw.decode('utf-8') or '{}')
        except Exception:
            payload = {}
        if path == '/api/auth/login':
            if payload.get('password') == 'pandadesk':
                self._json(200, {"token": "preview-token", "user": "Simalth"})
            else:
                self._json(401, {"error": "bad-credentials"})
            return
        if path == '/api/auth/logout':
            self._json(200, {"ok": True})
            return
        self._json(200, {})


if __name__ == '__main__':
    ThreadingHTTPServer(('127.0.0.1', PORT), Handler).serve_forever()
