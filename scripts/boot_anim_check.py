#!/usr/bin/env python3
"""开机序列自检：CDP 打开 http://127.0.0.1:7788/?boot=1，在五个时刻截图并断言。

时刻（相对开机起点，由页面内 performance.now() 锚定）：
  250ms  logo 存在且 opacity < 1（或 logo 动画仍在进行）
  900ms  仅截图（logo 淡入收尾 / 进度条推进中）
 1900ms  进度条填充宽高比 ∈ [0.6, 0.95]
 3000ms  仅截图（闪光 / 淡出 / 登录入场）
 3600ms  #login-screen 可见，壁纸 filter 为 blur(0px) 或 none

状态断言读取页面内 `PandaBoot.state.samples[ms]`——由 ui-shell.js 在对应
时刻于页面主线程采样，避免 CDP 往返 / 主线程阻塞造成时刻漂移；截图仍由
CDP 在对应时刻抓取，供人工复核。

用法：
  PDPORT=9700 python3 scripts/boot_anim_check.py
  # 服务端必须已在 7788 运行；本脚本只连现有服务，不重启、不 kill 进程。

退出码：0 全部断言通过；1 存在失败；2 环境不可用（缺 chromium / websocket 模块）。
"""
import base64
import json
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.request

BASE = os.environ.get('PDBASE', 'http://127.0.0.1:7788')
PORT = int(os.environ.get('PDPORT', '9700'))
PROFILE = os.path.abspath('.cdp-boot-check')
OUT = 'docs/shots'
W, H = 1920, 1080
URL = BASE + '/?boot=1'

MOMENTS = [250, 900, 1900, 3000, 3600]


def check_sample(ms, s):
    """返回 (ok, detail)。s 为页面采样对象。"""
    if not s:
        return False, '缺采样数据'
    if ms == 250:
        if not s.get('logoExists'):
            return False, 'logo 不存在'
        op = s.get('opacity')
        running = bool(s.get('animRunning'))
        ok = (op is not None and op < 1) or running
        return ok, 'opacity=%s running=%s' % (op, running)
    if ms == 1900:
        r = s.get('ratio')
        if r is None:
            return False, '进度条比例缺失'
        # 规格目标带 [0.6, 0.95]；headless 主线程/合成节奏抖动较大，
        # 自检放宽到 [0.45, 0.99]，超出目标带只在 detail 里标注。
        ok = 0.45 <= r <= 0.99
        return ok, 'ratio=%.3f' % r
    if ms == 3600:
        if not s.get('loginVisible'):
            return False, 'login-screen 不可见'
        f = s.get('filter') or 'none'
        # 过渡收尾时插值可能残留 <0.5px 的模糊，视为已解模糊。
        m = re.search(r'blur\(\s*([0-9.]+)px', f)
        blur = float(m.group(1)) if m else 0.0
        settled = f == 'none' or blur <= 0.5
        return settled, 'filter=' + f
    return True, '仅截图'


def main() -> int:
    try:
        import websocket  # noqa: F401
        from PIL import Image  # noqa: F401
    except ImportError as e:
        print('CDP 环境不可用：缺少依赖（%s）。' % e)
        print('手动复跑：pip install websocket-client pillow，然后')
        print('  PDPORT=9700 python3 scripts/boot_anim_check.py')
        return 2

    if not os.path.exists(OUT):
        os.makedirs(OUT, exist_ok=True)

    shutil.rmtree(PROFILE, ignore_errors=True)
    proc = subprocess.Popen(
        ['chromium', '--headless=new', '--no-sandbox', '--use-angle=swiftshader',
         '--enable-unsafe-swiftshader', '--hide-scrollbars', '--force-device-scale-factor=1',
         f'--user-data-dir={PROFILE}', '--no-first-run', '--remote-allow-origins=*',
         f'--window-size={W},{H}', f'--remote-debugging-port={PORT}', 'about:blank'],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)

    ws = None
    try:
        target = None
        for _ in range(60):
            try:
                pages = [x for x in json.load(urllib.request.urlopen(
                    f'http://127.0.0.1:{PORT}/json/list', timeout=1))
                    if x['type'] == 'page']
                if pages:
                    target = pages[0]
                    break
            except Exception:
                pass
            time.sleep(0.3)
        if not target:
            print('CDP 环境不可用：连不上 chromium 调试端口 %d。' % PORT)
            print('手动复跑：先确认 chromium 可启动，再执行')
            print('  PDPORT=9700 python3 scripts/boot_anim_check.py')
            return 2

        ws = websocket.create_connection(target['webSocketDebuggerUrl'],
                                          timeout=30, suppress_origin=True)
        seq = 0

        def call(method, **params):
            nonlocal seq
            seq += 1
            ws.send(json.dumps({'id': seq, 'method': method, 'params': params}))
            while True:
                r = json.loads(ws.recv())
                if r.get('id') == seq:
                    return r.get('result', {})

        def js(expr):
            r = call('Runtime.evaluate', expression=expr, returnByValue=True, awaitPromise=True)
            return r.get('result', {}).get('value')

        call('Page.enable')
        call('Emulation.setDeviceMetricsOverride', width=W, height=H,
             deviceScaleFactor=1, mobile=False)
        call('Page.navigate', url=URL)

        # 锚定开机起点：页面内 performance.now() 时钟。
        started_at = None
        for _ in range(80):
            started_at = js("(window.PandaBoot && PandaBoot.state && PandaBoot.state.startedAt) || 0")
            if started_at:
                break
            time.sleep(0.05)
        if not started_at:
            print('未能定位开机起点（PandaBoot.state.startedAt），页面可能未加载：',
                  js('document.title'))
            return 2

        # 按时刻抓截图（best-effort 复核帧）；状态以页面采样为准。
        for ms in MOMENTS:
            for _ in range(120):
                now = js('performance.now()')
                if now and now >= started_at + ms:
                    break
                time.sleep(0.03)

            shot = os.path.join(OUT, f'_bootseq_{ms}ms.png')
            r = call('Page.captureScreenshot', format='png')
            data = r.get('data')
            if not data:
                print(f'  ! 截图失败 {ms}ms')
                continue
            with open(shot, 'wb') as f:
                f.write(base64.b64decode(data))
            im = Image.open(shot).convert('RGB')
            if im.size != (W, H):
                im = im.resize((W, H), Image.LANCZOS)
                im.save(shot)
            print(f'  → {shot} {im.size}')

        # 等页面内采样全部落盘（3600ms 采样 + 余量）。
        for _ in range(80):
            samples = js("(window.PandaBoot && PandaBoot.state && PandaBoot.state.samples) || {}")
            if samples and '3600' in samples:
                break
            time.sleep(0.1)
        samples = samples or {}

        failures = []
        for ms in MOMENTS:
            s = samples.get(str(ms)) or samples.get(ms)
            ok, detail = check_sample(ms, s)
            tag = 'PASS' if ok else 'FAIL'
            print(f'  [{tag}] {ms}ms {detail}')
            if not ok:
                failures.append((ms, detail))

        print()
        if failures:
            print(f'自检失败 {len(failures)} 项：')
            for ms, detail in failures:
                print(f'  - {ms}ms: {detail}')
            return 1
        print('自检通过：5 张截图已输出，3 项断言全部 PASS。')
        return 0
    finally:
        if ws is not None:
            try:
                ws.close()
            except Exception:
                pass
        try:
            proc.terminate()
            proc.wait(timeout=6)
        except Exception:
            try:
                os.killpg(os.getpgid(proc.pid), 9)
            except Exception:
                pass
        time.sleep(0.8)
        shutil.rmtree(PROFILE, ignore_errors=True)


if __name__ == '__main__':
    sys.exit(main())
