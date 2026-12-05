#!/usr/bin/env python3
"""实时截图：等页面真正连上服务端后再拍，可选把鼠标移到指定元素上（拍 hover 态）。
用法: shot.py <url> <out.png> [hover-selector]
"""
import json, subprocess, time, urllib.request, websocket, sys, os, base64

PORT = 9341
URL, OUT = sys.argv[1], sys.argv[2]
HOVER = sys.argv[3] if len(sys.argv) > 3 else None
PROFILE = os.path.abspath('.cdp-shot')
import shutil
shutil.rmtree(PROFILE, ignore_errors=True)

proc = subprocess.Popen(['chromium', '--headless=new', '--no-sandbox', '--use-angle=swiftshader',
                         '--enable-unsafe-swiftshader', '--hide-scrollbars', '--force-device-scale-factor=1',
                         f'--user-data-dir={PROFILE}', '--no-first-run', '--remote-allow-origins=*',
                         '--window-size=1600,1000', f'--remote-debugging-port={PORT}', URL],
                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

target = None
for _ in range(60):
    try:
        pages = [x for x in json.load(urllib.request.urlopen(f'http://127.0.0.1:{PORT}/json/list', timeout=1)) if x['type'] == 'page']
        http = [x for x in pages if x.get('url', '').startswith('http')]
        if http:
            target = http[0]
            break
    except Exception:
        pass
    time.sleep(0.3)

ws = websocket.create_connection(target['webSocketDebuggerUrl'], timeout=30, suppress_origin=True)
seq = 0
def call(method, **params):
    global seq
    seq += 1
    ws.send(json.dumps({'id': seq, 'method': method, 'params': params}))
    while True:
        r = json.loads(ws.recv())
        if r.get('id') == seq:
            return r.get('result', {})

def js(expr):
    return call('Runtime.evaluate', expression=expr, returnByValue=True).get('result', {}).get('value')

time.sleep(9)
# 等 WebGL 桌面真正画出窗口
for _ in range(20):
    if js("(document.getElementById('windows')||{}).textContent") not in (None, '0', ''):
        break
    time.sleep(0.5)
if HOVER:
    box = js(f"""(() => {{ const el = document.querySelector({json.dumps(HOVER)}); if (!el) return null;
      const r = el.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]; }})()""")
    if box:
        x, y = box
        call('Input.dispatchMouseEvent', type='mouseMoved', x=x, y=y, button='none')
        time.sleep(1.0)
        print('hover chain:', js("[...document.querySelectorAll(':hover')].map(e=>e.tagName+'.'+e.className).join(' > ')")[:160])
shot = call('Page.captureScreenshot', format='png', captureBeyondViewport=False)
open(OUT, 'wb').write(base64.b64decode(shot['data']))
print('saved', OUT, js("(document.getElementById('windows')||{}).textContent"), 'windows')
ws.close()
proc.terminate()
