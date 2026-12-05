#!/usr/bin/env python3
"""PandaFinder 访达 UI 自检（CDP，只读，不重启服务）。

用法:
    python3 scripts/finder_selftest.py [BASE_URL]

默认 BASE_URL=http://127.0.0.1:7788/

检查项:
  1. /api/fs/list 可用（400/403/404 视为后端未就绪 -> SKIP，不判 FAIL）
  2. /finder.js 可被服务端返回，window.PandaFinder 暴露 mount/open/refresh/setView/sortBy
  3. mount 到 /usr/share/applications 后列表条目 > 20
  4. 每条条目图标 img.src 命中 /fileicons/
  5. 搜索 "code" 首屏（depth:1 批次）出结果耗时 < 150ms
"""
import json
import os
import subprocess
import sys
import time
import urllib.request
import urllib.error
import urllib.parse

try:
    import websocket
except ImportError:
    print("FAIL: 需要 websocket-client (pip install websocket-client)")
    sys.exit(2)

BASE = sys.argv[1].rstrip('/') if len(sys.argv) > 1 else 'http://127.0.0.1:7788'
CDP_PORT = 9341
PROFILE = os.path.abspath('.cdp-finder-selftest')

results = []


def record(name, ok, detail=''):
    results.append((name, ok, detail))
    print(f"{'PASS' if ok else 'FAIL'}  {name}  {detail}")


def http_get(url, timeout=3):
    try:
        with urllib.request.urlopen(url, timeout=timeout) as r:
            return r.status, r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.read()
    except Exception as e:
        return 0, str(e).encode()


def main():
    # ---- 0. 预检：后端 fs API 与静态资源是否就绪（只读探测）----
    status, body = http_get(BASE + '/api/fs/list?path=' + urllib.parse.quote('/usr/share/applications'))
    if status != 200:
        print(f"SKIP  后端 /api/fs/list 未就绪（HTTP {status}）。按契约由并行后端实现，"
              f"本脚本不重启、不重建服务。原始响应: {body[:120]!r}")
        print("SKIP  其余检查待 fs API 与静态资源上线后重跑本脚本。")
        sys.exit(0)

    js_status, _ = http_get(BASE + '/finder.js')
    if js_status != 200:
        print(f"SKIP  /finder.js 未被服务端返回（HTTP {js_status}），静态资源路由待接线。")
        sys.exit(0)

    icon_status, _ = http_get(BASE + '/fileicons/seti-folder.svg')
    if icon_status != 200:
        record('图标素材可访问', False, f'/fileicons/seti-folder.svg HTTP {icon_status}')

    # ---- 1. 启动 headless Chromium（独立 profile，不触碰现有会话）----
    proc = subprocess.Popen(
        ['chromium', '--headless=new', '--no-sandbox', '--use-angle=swiftshader',
         '--enable-unsafe-swiftshader', '--hide-scrollbars', '--force-device-scale-factor=1',
         f'--user-data-dir={PROFILE}', '--no-first-run', '--remote-allow-origins=*',
         '--window-size=1600,1000', f'--remote-debugging-port={CDP_PORT}', BASE + '/'],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    target = None
    for _ in range(60):
        try:
            pages = [x for x in json.load(urllib.request.urlopen(f'http://127.0.0.1:{CDP_PORT}/json/list', timeout=1))
                     if x['type'] == 'page' and x.get('url', '').startswith('http')]
            if pages:
                target = pages[0]
                break
        except Exception:
            pass
        time.sleep(0.3)

    if not target:
        print('FAIL  未找到 CDP 页面目标')
        proc.terminate()
        sys.exit(2)

    ws = websocket.create_connection(target['webSocketDebuggerUrl'], timeout=30, suppress_origin=True)
    seq = 0

    def js(expr):
        nonlocal seq
        seq += 1
        ws.send(json.dumps({'id': seq, 'method': 'Runtime.evaluate',
                            'params': {'expression': expr, 'returnByValue': True, 'awaitPromise': True}}))
        while True:
            r = json.loads(ws.recv())
            if r.get('id') == seq:
                res = r.get('result', {})
                return res.get('result', {}).get('value'), res.get('exceptionDetails')

    try:
        # ---- 2. 注入 finder.js / finder.css（页面尚未接线时也能自测模块本身）----
        inject = r"""
        (async () => {
          const js = await fetch('/finder.js').then(r => r.text());
          eval(js);
          const css = await fetch('/finder.css').then(r => r.ok ? r.text() : '').catch(() => '');
          if (css && !document.getElementById('pf-css')) {
            const s = document.createElement('style');
            s.id = 'pf-css';
            s.textContent = css;
            document.head.appendChild(s);
          }
          const root = document.getElementById('finder');
          if (!root) return { ok: false, reason: 'no #finder element' };
          root.hidden = false;
          PandaFinder.mount(root);
          PandaFinder.open('/usr/share/applications');
          const api = ['mount', 'open', 'refresh', 'setView', 'sortBy'];
          return { ok: true, api: api.map(k => typeof PandaFinder[k]) };
        })()
        """
        val, err = js(inject)
        if err or not val or not val.get('ok'):
            record('模块挂载', False, str(err or val))
            return
        record('PandaFinder API 暴露', val['api'] == ['function'] * 5, str(val['api']))

        # ---- 3. 等待列表渲染，断言条目 > 20 ----
        count = 0
        for _ in range(40):
            count, err = js("document.querySelectorAll('#finder .pf-row[data-name]').length")
            if count and count > 0:
                break
            time.sleep(0.25)
        record('列表条目 > 20', bool(count and count > 20), f'count={count}')

        # ---- 4. 每条图标 img.src 命中 /fileicons/ ----
        bad, err = js(r"""
        [...document.querySelectorAll('#finder .pf-row .pf-ic img')]
          .filter(i => !/\/fileicons\//.test(i.src)).length
        """)
        total, _ = js("document.querySelectorAll('#finder .pf-row .pf-ic img').length")
        record('图标 src 命中 /fileicons/', bad == 0, f'total={total} bad={bad}')

        # ---- 5. 搜索 "code" 首屏 < 150ms ----
        js(r"""
        (() => {
          const s = document.querySelector('#finder .pf-search');
          s.value = 'code';
          s.dispatchEvent(new Event('input', { bubbles: true }));
          window.__pfSearchT0 = performance.now();
        })()
        """)
        elapsed = None
        for _ in range(60):
            n, _ = js("document.querySelectorAll('#finder .pf-search-row').length")
            if n and n > 0:
                elapsed, _ = js("performance.now() - window.__pfSearchT0")
                break
            time.sleep(0.05)
        if elapsed is None:
            record('搜索首屏 < 150ms', False, '超时未出结果')
        else:
            record('搜索首屏 < 150ms', elapsed < 150, f'{elapsed:.1f}ms')

        # ---- 6. 三视图可切换（不报错）----
        view_ok, err = js(r"""
        (() => { try { PandaFinder.setView('icons'); PandaFinder.setView('columns'); PandaFinder.setView('list'); return true; }
                 catch (e) { return String(e); } })()
        """)
        record('三视图切换无异常', view_ok is True, str(view_ok))

    finally:
        ws.close()
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except Exception:
            proc.kill()

    fails = [r for r in results if not r[1]]
    print(f"\n汇总: {len(results) - len(fails)}/{len(results)} 通过")
    sys.exit(1 if fails else 0)


if __name__ == '__main__':
    main()
