#!/usr/bin/env python3
"""实时（非虚拟时间）跑页面内自测：等真实 WS 往返，然后读 #selftest-out。"""
import json, subprocess, time, urllib.request, websocket, sys, os

PORT = 9340
URL = sys.argv[1] if len(sys.argv) > 1 else 'http://127.0.0.1:7788/?selftest=1'
PROFILE = os.path.abspath('.cdp-selftest')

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
if not target:
    print('no target'); proc.terminate(); sys.exit(2)

ws = websocket.create_connection(target['webSocketDebuggerUrl'], timeout=30, suppress_origin=True)
seq = 0
def js(expr):
    global seq
    seq += 1
    ws.send(json.dumps({'id': seq, 'method': 'Runtime.evaluate',
                        'params': {'expression': expr, 'returnByValue': True, 'awaitPromise': True}}))
    while True:
        r = json.loads(ws.recv())
        if r.get('id') == seq:
            return r.get('result', {}).get('result', {}).get('value'), r.get('result', {}).get('exceptionDetails')

data = None
for _ in range(40):
    val, err = js("(() => { const p = document.getElementById('selftest-out'); return p ? p.textContent : ''; })()")
    if val:
        data = val
        break
    if err:
        print('eval error:', err.get('text'))
    time.sleep(0.7)

if not data:
    print('selftest 未产出结果，title=', js('document.title')[0])
else:
    d = json.loads(data)
    print(f"PASS {d['pass']}/{d['total']}")
    for it in d['items']:
        if not it['ok']:
            print('  FAIL', it['name'], '|', str(it['detail'])[:160])
ws.close()
proc.terminate()
