import json, subprocess, time, urllib.request, websocket, os, shutil

PORT = 9342
URL = 'http://127.0.0.1:7788/?open=store'
P = os.path.abspath('.cdp-insp')
shutil.rmtree(P, ignore_errors=True)
proc = subprocess.Popen(['chromium', '--headless=new', '--no-sandbox', '--use-angle=swiftshader',
                         '--enable-unsafe-swiftshader', '--hide-scrollbars', f'--user-data-dir={P}',
                         '--no-first-run', '--remote-allow-origins=*', '--window-size=1600,1000',
                         f'--remote-debugging-port={PORT}', URL],
                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
t = None
for _ in range(60):
    try:
        pg = [x for x in json.load(urllib.request.urlopen(f'http://127.0.0.1:{PORT}/json/list'))
              if x['type'] == 'page' and x.get('url', '').startswith('http')]
        if pg:
            t = pg[0]
            break
    except Exception:
        pass
    time.sleep(0.3)
ws = websocket.create_connection(t['webSocketDebuggerUrl'], timeout=30, suppress_origin=True)


def js(expr):
    ws.send(json.dumps({'id': 1, 'method': 'Runtime.evaluate',
                        'params': {'expression': expr, 'returnByValue': True}}))
    while True:
        r = json.loads(ws.recv())
        if r.get('id') == 1:
            return r['result']['result'].get('value')


time.sleep(9)
expr = ("(function(){var w=document.getElementById('store');var g=document.getElementById('app-grid');"
        "var c=document.querySelector('#app-grid > *');var r=c?c.getBoundingClientRect():null;"
        "return {win:[Math.round(w.getBoundingClientRect().width),w.scrollWidth,w.clientWidth],"
        "grid:[Math.round(g.getBoundingClientRect().left),Math.round(g.getBoundingClientRect().width),g.scrollWidth],"
        "pad:[getComputedStyle(w).paddingRight,getComputedStyle(g).paddingLeft,getComputedStyle(g).paddingRight,getComputedStyle(g).columnGap],"
        "card:r?[Math.round(r.left),Math.round(r.right),Math.round(r.width)]:null};})()")
print(js(expr))
print('hidden', js("document.getElementById('store').hidden"))
ws.close()
proc.terminate()
