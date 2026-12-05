#!/usr/bin/env python3
"""批量场景截图 v2：真鼠标真键盘驱动，1920×1080 精确视口，一次 chromium 多标签页。

用法: shots.py [前缀...]   例如 shots.py 09 10 只拍这两组
"""
import base64, json, os, shutil, subprocess, sys, time, urllib.request, websocket
from PIL import Image

PORT = 9351
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), '..'))
OUTDIR = os.path.join(ROOT, 'docs', 'shots')
PROFILE = os.path.join(ROOT, '.cdp-shots')
BASE = 'http://127.0.0.1:7788'
W, H = 1920, 1080

KEYS = {' ': (' ', 'Space'), '\n': ('\r', 'Enter')}
for c in 'abcdefghijklmnopqrstuvwxyz':
    KEYS[c] = (c, 'Key' + c.upper())
for c in '0123456789':
    KEYS[c] = (c, 'Digit' + c)
for c in '-_.:':
    KEYS[c] = (c, 'Minus' if c == '-' else 'Period')

# steps: ("click"|"clickText"|"js"|"type"|"key"|"hover"|"waitSel"|"sleep", payload)
SPECS = {
    '01': dict(path='/', steps=[('sleep', 2.4)]),
    '02': dict(path='/?theme=dark&open=settings', steps=[('sleep', 3.0)]),
    '03': dict(path='/?open=finder', steps=[('waitSel', '#finder-grid'), ('click', '#finder nav button[data-path="/usr/share/applications"]'), ('sleep', 2.0)]),
    '04': dict(path='/?open=settings', steps=[('click', '#settings nav button[data-pane="appearance"]'), ('sleep', 1.6)]),
    '05': dict(path='/?open=settings', steps=[('click', '#settings nav button[data-pane="desktop"]'), ('sleep', 1.6)]),
    '06': dict(path='/?open=settings', steps=[('click', '#settings nav button[data-pane="displays"]'), ('sleep', 1.6)]),
    '07': dict(path='/?open=settings', steps=[('click', '#settings nav button[data-pane="network"]'), ('sleep', 1.6)]),
    '08': dict(path='/?open=store', steps=[('waitSel', '.app-card'), ('sleep', 1.6)]),
    '09': dict(path='/?open=store', steps=[('waitSel', '.app-card'), ('click', '.app-card[data-id="org.gimp.GIMP"]'), ('waitSel', '.store-detail, .detail-page, #store-detail, .buy-btn'), ('sleep', 2.2)]),
    '10': dict(path='/?open=store', steps=[('waitSel', '.app-card'),
                                          ('js', '(()=>{const c=document.querySelector(\'.app-card[data-id="org.gnome.TextEditor"]\'); if(c) c.scrollIntoView({block:"center"});})()'),
                                          ('sleep', 1.0), ('click', '.app-card[data-id="org.gnome.TextEditor"]'), ('waitSel', '.buy-btn'), ('sleep', 1.4),
                                          ('click', '#detail-buy'), ('sleep', 2.8)]),
    '11': dict(path='/', steps=[('sleep', 2.6)]),
    '12': dict(path='/?safari=1&tabs=https://github.com|https://example.com', steps=[('sleep', 6.0)]),
    '13': dict(path='/?safari=1&tabs=https://ip.sb&server=1', steps=[('sleep', 7.0)]),
    '14': dict(path='/', steps=[('clickxy', (420, 300)), ('sleep', 1.8)]),
    '15': dict(path='/?open=calc', steps=[('click', '#calc-sci'), ('sleep', 0.9), ('click', '.calc-keys button[data-key="1"]'), ('click', '.calc-keys button[data-key="2"]'),
                                         ('click', '.calc-keys button[data-key="*"]'), ('click', '.calc-keys button[data-key="3"]'),
                                         ('click', '.calc-keys button[data-key="4"]'), ('click', '.calc-keys button[data-key="="]'), ('sleep', 1.0)]),
    '16': dict(path='/?open=notes', steps=[('sleep', 2.2)]),
    '17': dict(path='/?open=reminders', steps=[('sleep', 2.2)]),
    '18': dict(path='/?open=finder', steps=[('waitSel', '#finder-grid'), ('click', '#finder nav button[data-path="~/Desktop"]'), ('sleep', 1.6), ('dblclick', '#finder-grid .file-item'), ('sleep', 2.4)]),
    '19': dict(path='/', steps=[('click', '#spot-btn'), ('sleep', 1.0), ('js', '(()=>{const i=document.getElementById("spot-input");i.value="设置";i.dispatchEvent(new Event("input",{bubbles:true}))})()'), ('sleep', 1.4)]),
    '20': dict(path='/?open=finder,calc,settings', steps=[('sleep', 2.2), ('key', ('ArrowUp', 'ArrowUp', 2)), ('sleep', 2.2)]),
    '21': dict(path='/', steps=[('click', '#cc-btn'), ('sleep', 1.6)]),
    '22': dict(path='/', steps=[('click', '#clock'), ('sleep', 1.6)]),
    '23': dict(path='/', steps=[('click', '.dock-item[data-app="launchpad"]'), ('sleep', 2.2)]),
    '24': dict(path='/?open=finder', steps=[('waitSel', '#finder'), ('hover', '#finder .lights'), ('sleep', 1.4)]),
}
NAMES = {
    '01': '桌面-默认', '02': '桌面-深色', '03': '访达-应用程序列表', '04': '设置-外观', '05': '设置-桌面与程序坞',
    '06': '设置-显示器', '07': '设置-网络', '08': '商店-精选', '09': '商店-详情', '10': '商店-安装进度',
    '11': '桌面-安装后图标', '12': 'Safari-多标签', '13': 'Safari-服务器模式', '14': '终端-命令输出',
    '15': '计算器-科学模式', '16': '备忘录', '17': '提醒事项', '18': '预览', '19': 'Spotlight',
    '20': '任务控制', '21': '控制中心', '22': '通知中心', '23': '启动台', '24': '交通灯-hover',
}


class Tab:
    def __init__(self, target):
        self.ws = websocket.create_connection(target['webSocketDebuggerUrl'], timeout=90, suppress_origin=True)
        self.seq = 0
        self.id = target['id']

    def call(self, method, **params):
        self.seq += 1
        self.ws.send(json.dumps({'id': self.seq, 'method': method, 'params': params}))
        while True:
            r = json.loads(self.ws.recv())
            if r.get('id') == self.seq:
                return r.get('result', {})

    def js(self, expr):
        r = self.call('Runtime.evaluate', expression=expr, returnByValue=True, awaitPromise=True)
        return r.get('result', {}).get('value')

    def center(self, sel):
        return self.js(f"""(() => {{ const el = document.querySelector({json.dumps(sel)}); if (!el) return null;
            const r = el.getBoundingClientRect(); if (r.width === 0 || r.height === 0) return null;
            return [r.left + r.width / 2, r.top + r.height / 2]; }})()""")

    def click_at(self, x, y):
        self.call('Input.dispatchMouseEvent', type='mouseMoved', x=x, y=y, button='none')
        time.sleep(0.12)
        self.call('Input.dispatchMouseEvent', type='mousePressed', x=x, y=y, button='left', clickCount=1, buttons=1)
        time.sleep(0.06)
        self.call('Input.dispatchMouseEvent', type='mouseReleased', x=x, y=y, button='left', clickCount=1, buttons=0)
        time.sleep(0.35)

    def click(self, sel, timeout=8):
        t0 = time.time()
        while time.time() - t0 < timeout:
            box = self.center(sel)
            if box:
                self.click_at(*box)
                return True
            time.sleep(0.3)
        print('    ! 找不到', sel)
        return False

    def type(self, text):
        for ch in text:
            key, code = KEYS.get(ch, (ch, ''))
            self.call('Input.dispatchKeyEvent', type='keyDown', key=key, code=code, text=ch if ch not in ('\n',) else None)
            self.call('Input.dispatchKeyEvent', type='keyUp', key=key, code=code)
            time.sleep(0.05)

    def dblclick(self, sel, timeout=8):
        t0 = time.time()
        while time.time() - t0 < timeout:
            box = self.center(sel)
            if box:
                x, y = box
                self.call('Input.dispatchMouseEvent', type='mouseMoved', x=x, y=y, button='none')
                for n in (1, 2):
                    self.call('Input.dispatchMouseEvent', type='mousePressed', x=x, y=y, button='left', clickCount=n, buttons=1)
                    time.sleep(0.05)
                    self.call('Input.dispatchMouseEvent', type='mouseReleased', x=x, y=y, button='left', clickCount=n, buttons=0)
                    time.sleep(0.05)
                time.sleep(0.35)
                return True
            time.sleep(0.3)
        print('    ! 找不到', sel)
        return False

    def key(self, key, code, modifiers=0):
        self.call('Input.dispatchKeyEvent', type='rawKeyDown', key=key, code=code, modifiers=modifiers)
        time.sleep(0.05)
        self.call('Input.dispatchKeyEvent', type='keyUp', key=key, code=code, modifiers=modifiers)

    def close(self):
        try:
            self.ws.close()
        except Exception:
            pass


def http_json(path, method='GET'):
    req = urllib.request.Request(f'http://127.0.0.1:{PORT}{path}', method=method)
    return json.load(urllib.request.urlopen(req, timeout=10))


def new_tab():
    for _ in range(20):
        try:
            return Tab(http_json('/json/new?about:blank', 'PUT'))
        except Exception:
            time.sleep(0.4)
    raise SystemExit('无法新建标签页')


def wait_scene(tab, timeout=14):
    t0 = time.time()
    while time.time() - t0 < timeout:
        if tab.js("!!document.querySelector('.desk-window:not([hidden]), #launchpad:not([hidden])')") or \
           (tab.js("(document.getElementById('windows')||{}).textContent") or '0') != '0':
            time.sleep(0.5)
            return True
        time.sleep(0.4)
    return False


def crop_black_band(path):
    im = Image.open(path).convert('RGB')
    w, h = im.size
    px = im.load()
    n = 0
    for y in range(h - 1, max(0, h - 160), -1):
        if all(sum(px[x, y]) < 24 for x in range(0, w, 97)):
            n += 1
        else:
            break
    if n >= 20:
        im.crop((0, 0, w, h - n)).save(path)
    return n


def run(key, spec):
    name = f'{key}-{NAMES[key]}'
    tab = new_tab()
    tab.call('Page.enable')
    tab.call('Runtime.enable')
    tab.call('Emulation.setDeviceMetricsOverride', width=W, height=H, deviceScaleFactor=1, mobile=False)
    tab.call('Page.navigate', url=BASE + spec['path'])
    wait_scene(tab)
    time.sleep(1.0)
    for kind, payload in spec['steps']:
        if kind == 'click':
            tab.click(payload)
        elif kind == 'clickText':
            tab.js(f"""(() => {{ const root = document.querySelector({json.dumps(payload[0])});
                const el = [...root.querySelectorAll('*')].find(e => e.textContent.trim() === {json.dumps(payload[1])} && e.children.length === 0);
                if (el) el.click(); }})()""")
            time.sleep(0.5)
        elif kind == 'dblclick':
            tab.dblclick(payload)
        elif kind == 'clickxy':
            tab.click_at(payload[0], payload[1])
        elif kind == 'js':
            tab.js(payload)
        elif kind == 'type':
            tab.type(payload)
        elif kind == 'key':
            tab.key(*payload)
        elif kind == 'hover':
            box = tab.center(payload)
            if box:
                tab.call('Input.dispatchMouseEvent', type='mouseMoved', x=box[0], y=box[1], button='none')
        elif kind == 'waitSel':
            t0 = time.time()
            while time.time() - t0 < 10 and not tab.center(payload):
                time.sleep(0.3)
        elif kind == 'sleep':
            time.sleep(payload)
    shot = tab.call('Page.captureScreenshot', format='png', captureBeyondViewport=False)
    out = os.path.join(OUTDIR, name + '.png')
    open(out, 'wb').write(base64.b64decode(shot['data']))
    crop = crop_black_band(out)
    im = Image.open(out)
    if 'theme=dark' in spec['path']:
        req = urllib.request.Request(BASE + '/api/theme', data=json.dumps({'mode': 'light'}).encode(),
                                     headers={'content-type': 'application/json'}, method='POST')
        urllib.request.urlopen(req, timeout=5).read()
    print(f'{name}: {im.size[0]}x{im.size[1]} crop={crop} err={(tab.js("window.__bootError||") or "")[:60]}')
    tab.close()
    try:
        http_json(f'/json/close/{tab.id}')
    except Exception:
        pass


def main():
    picks = [a for a in sys.argv[1:]] or sorted(SPECS)
    os.makedirs(OUTDIR, exist_ok=True)
    shutil.rmtree(PROFILE, ignore_errors=True)
    proc = subprocess.Popen(['chromium', '--headless=new', '--no-sandbox', '--use-angle=swiftshader',
                             '--enable-unsafe-swiftshader', '--hide-scrollbars', '--force-device-scale-factor=1',
                             f'--user-data-dir={PROFILE}', '--no-first-run', '--remote-allow-origins=*',
                             f'--window-size={W},{H}', f'--remote-debugging-port={PORT}', 'about:blank'],
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    for _ in range(80):
        try:
            http_json('/json/list')
            break
        except Exception:
            time.sleep(0.3)
    try:
        req = urllib.request.Request(BASE + '/api/theme', data=json.dumps({'mode': 'light'}).encode(),
                                     headers={'content-type': 'application/json'}, method='POST')
        urllib.request.urlopen(req, timeout=5).read()
        scratch = new_tab()
        scratch.call('Page.enable')
        scratch.call('Page.navigate', url=BASE + '/')
        time.sleep(3.0)
        scratch.js("localStorage.removeItem('pandadesk-safari-v2');localStorage.removeItem('pandadesk-safari-private');localStorage.removeItem('pandadesk-notifications')")
        scratch.close()
        for key in picks:
            run(key, SPECS[key])
    finally:
        proc.terminate()
        shutil.rmtree(PROFILE, ignore_errors=True)


if __name__ == '__main__':
    main()
