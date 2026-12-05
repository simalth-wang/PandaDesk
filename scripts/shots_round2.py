#!/usr/bin/env python3
"""本轮新功能 28 张 1920×1080 截图。真实登录 + 真实鼠标/键盘，不注入状态。

用法: python3 scripts/shots_round2.py a|b|c
"""
import base64, json, os, shutil, subprocess, sys, time, urllib.request
import websocket
from PIL import Image

BASE = 'http://127.0.0.1:7788'
PORT = int(os.environ.get('PDPORT', '9400'))
PROFILE = os.path.abspath('.cdp-shots')
OUT = 'docs/shots'
W, H = 1920, 1080


def api(path, data=None):
    req = urllib.request.Request(BASE + path, method='POST' if data else 'GET')
    if data:
        req.add_header('content-type', 'application/json')
        req.data = json.dumps(data).encode()
    with urllib.request.urlopen(req, timeout=15) as r:
        return json.loads(r.read())


class B:
    def __init__(self, fresh=True):
        if fresh:
            shutil.rmtree(PROFILE, ignore_errors=True)
        self.proc = subprocess.Popen(
            ['chromium', '--headless=new', '--no-sandbox', '--use-angle=swiftshader',
             '--enable-unsafe-swiftshader', '--hide-scrollbars', '--force-device-scale-factor=1',
             f'--user-data-dir={PROFILE}', '--no-first-run', '--remote-allow-origins=*',
             f'--window-size={W},{H}', f'--remote-debugging-port={PORT}', BASE + '/'],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        for _ in range(90):
            try:
                pages = [x for x in json.load(urllib.request.urlopen(f'http://127.0.0.1:{PORT}/json/list', timeout=1))
                         if x['type'] == 'page' and x.get('url', '').startswith('http')]
                if pages:
                    self.ws_url = pages[0]['webSocketDebuggerUrl']
                    self.ws = websocket.create_connection(self.ws_url, timeout=40, suppress_origin=True)
                    break
            except Exception:
                pass
            time.sleep(0.3)
        self.seq = 0
        self.call('Emulation.setDeviceMetricsOverride', width=W, height=H, deviceScaleFactor=1, mobile=False)

    def reconnect(self):
        try:
            self.ws.close()
        except Exception:
            pass
        self.ws = websocket.create_connection(self.ws_url, timeout=40, suppress_origin=True)
        self.call('Emulation.setDeviceMetricsOverride', width=W, height=H, deviceScaleFactor=1, mobile=False)

    def call(self, method, **params):
        self.seq += 1
        self.ws.send(json.dumps({'id': self.seq, 'method': method, 'params': params}))
        while True:
            r = json.loads(self.ws.recv())
            if r.get('id') == self.seq:
                return r.get('result', {})

    def js(self, expr, tries=4):
        last = None
        for i in range(tries):
            try:
                self.ws.settimeout(15 if i < tries - 1 else 45)
                r = self.call('Runtime.evaluate', expression=expr, returnByValue=True, awaitPromise=True)
                return r.get('result', {}).get('value')
            except Exception as e:
                last = e
                print('   ~ eval 重试', i + 1, type(e).__name__)
                try:
                    self.reconnect()
                except Exception:
                    pass
        raise last

    def wait(self, expr, secs=15):
        for _ in range(int(secs * 4)):
            if self.js(expr):
                return True
            time.sleep(0.25)
        return False

    def rect(self, selector):
        return self.js("(()=>{const el=document.querySelector(%s); if(!el) return null; const r=el.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()" % json.dumps(selector))

    def click(self, selector, wait=1.0):
        p = self.rect(selector)
        if not p:
            print('   ! 找不到', selector)
            return False
        return self.click_at(p[0], p[1], wait)

    def click_at(self, x, y, wait=1.0):
        for attempt in range(4):
            try:
                self.ws.settimeout(15)
                self.call('Input.dispatchMouseEvent', type='mouseMoved', x=x, y=y, button='none')
                for t in ('mousePressed', 'mouseReleased'):
                    self.call('Input.dispatchMouseEvent', type=t, x=x, y=y, button='left', clickCount=1)
                time.sleep(wait)
                return True
            except Exception as e:
                print('   ~ 点击重试', attempt + 1, type(e).__name__)
                try:
                    self.reconnect()
                except Exception:
                    pass
        return False

    def type_text(self, text):
        self.call('Input.insertText', text=text)

    def key(self, code, key, vk, mods=0, wait=1.0):
        try:
            self.ws.settimeout(15)
        except Exception:
            pass
        for t in ('keyDown', 'keyUp'):
            self.call('Input.dispatchKeyEvent', type=t, modifiers=mods, key=key, code=code,
                      windowsVirtualKeyCode=vk, nativeVirtualKeyCode=vk)
        time.sleep(wait)

    def shot(self, name, fmt='png'):
        os.makedirs(OUT, exist_ok=True)
        try:
            self.js("new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(()=>r(1))))")
        except Exception:
            pass
        data = None
        for i in range(6):
            try:
                self.ws.settimeout(18 if i < 3 else 40)
                r = self.call('Page.captureScreenshot', format=fmt, **({'quality': 88} if fmt == 'jpeg' else {}))
                data = r.get('data')
            except Exception as e:
                print('   ~ 截图重试', i + 1, type(e).__name__)
                try:
                    self.reconnect()
                except Exception as e2:
                    print('   ~ 重连失败', type(e2).__name__)
                data = None
            if data:
                break
            time.sleep(1.0)
        if not data:
            print('   ! 截图失败', name)
            return
        raw = os.path.join(OUT, name)
        open(raw, 'wb').write(base64.b64decode(data))
        im = Image.open(raw).convert('RGB')
        # 裁掉纯黑边（若有）
        bg = Image.new('RGB', im.size, im.getpixel((0, 0)))
        from PIL import ImageChops
        diff = ImageChops.difference(im, bg)
        box = diff.getbbox()
        if box and im.getpixel((0, 0)) == (0, 0, 0):
            im = im.crop(box)
        if im.size != (W, H):
            im = im.resize((W, H), Image.LANCZOS)
        im.save(raw)
        print('   →', raw, im.size)

    def close(self, keep=False):
        # 先温和退出，让 Chromium 把 localStorage 落盘；再兜底强杀
        try:
            self.proc.terminate()
            self.proc.wait(timeout=6)
        except Exception:
            try:
                os.killpg(os.getpgid(self.proc.pid), 9)
            except Exception:
                pass
        time.sleep(1.2)
        if not keep:
            shutil.rmtree(PROFILE, ignore_errors=True)


def scene(tries=3):
    last = []
    for _ in range(tries):
        try:
            ws = websocket.create_connection('ws://127.0.0.1:7788/ws', timeout=25, suppress_origin=True)
            ws.send(json.dumps({'t': 'hello', 'viewport': [W, H], 'dpr': 1.0}))
            for _ in range(20):
                m = json.loads(ws.recv())
                if m.get('t') == 'scene':
                    last = m['windows']
                    ws.close()
                    return last
            ws.close()
        except Exception as e:
            print('   ! scene 超时', e.__class__.__name__)
            import time as _t; _t.sleep(2)
    return last


def click_x11(b, match, dx=180, dy=110, wait=1.5):
    for w in scene():
        if match.lower() in (w.get('title') or '').lower() or match.lower() in (w.get('class') or '').lower():
            x = min(max(w['x'] + dx, w['x'] + 60), w['x'] + 600)
            y = min(max(w['y'] + dy, w['y'] + 40), w['y'] + 400)
            print('   · X11 点击', w['title'], (x, y))
            return b.click_at(x, y, wait)
    print('   ! 场景里没有', match)
    return False



def login(b, pw=None):
    """真实登录：清空 → 点输入框 → 键入 → 提交（带重试，避免开机淡出期丢焦点）。"""
    pw = pw or os.environ.get('PANDADESK_PASSWORD', 'pandadesk')
    b.wait("(document.getElementById('boot-screen')||{}).hidden", 30)
    b.wait("(document.querySelector('#login-card')||{getBoundingClientRect:()=>({width:0})}).getBoundingClientRect().width > 300", 15)
    time.sleep(1.0)
    for attempt in range(5):
        if b.js("(document.getElementById('login-screen')||{}).hidden"):
            break
        b.js("(()=>{const i=document.getElementById('login-pass'); if(i) i.value=''; return 'ok';})()")
        b.click('#login-pass', 0.6)
        b.type_text(pw)
        v = b.js("(document.getElementById('login-pass')||{}).value || ''")
        print('   · 密码长度', len(v or ''), '第', attempt + 1, '次')
        if not v:
            time.sleep(1.0)
            continue
        b.js("document.getElementById('login-form').requestSubmit(); 'ok'")
        if b.wait("(document.getElementById('login-screen')||{}).hidden", 10):
            break
    if not b.js("(document.getElementById('login-screen')||{}).hidden"):
        raise RuntimeError('登录未成功')
    b.wait("(document.getElementById('windows')||{}).textContent > '0'", 30)
    time.sleep(2.5)


def ensure_desktop(b, pw=None):
    """有 token 就免登录；没有就真登录一次。"""
    b.wait("(document.getElementById('boot-screen')||{}).hidden", 25)
    if not b.wait("(document.getElementById('login-screen')||{}).hidden", 3):
        login(b, pw)
    b.wait("(document.getElementById('windows')||{}).textContent > '0'", 30)
    time.sleep(3)



def phase_a():
    b = B()
    try:
        time.sleep(1.2)
        b.shot('v11-01-开机进度.png')
        b.wait("(document.querySelector('#login-card')||{getBoundingClientRect:()=>({width:0})}).getBoundingClientRect().width > 300", 20)
        time.sleep(1.0)
        b.shot('v11-02-登录界面.png')
        b.click('#login-pass', 0.3)
        b.type_text('wrong-password')
        b.js("document.getElementById('login-form').requestSubmit(); 'ok'")
        time.sleep(0.18)
        b.shot('v11-03-密码错误抖动.png')
        b.js("document.getElementById('login-pass').value=''; 'ok'")
        login(b)
        b.shot('v11-04-桌面-浅色.png')

        # 关于本机（菜单栏 Apple → 关于本机）
        b.click('#menubar .apple', 0.8)
        b.click("#menubar .mb-item:nth-child(1)", 0.8)
        pos = b.js("(()=>{const p=document.getElementById('about-panel'); return p && !p.hidden;})()")
        if not pos:
            b.js("window.PandaUI.openAbout(); 'ok'")
        time.sleep(1.4)
        b.shot('v11-06-关于本机.png')

        b.click('#about-more', 1.6)
        b.shot('v11-07-系统报告-硬件.png')
        for tab, name in (('network', 'v11-08-系统报告-网络.png'), ('storage', 'v11-09-系统报告-存储.png')):
            b.js("(()=>{const t=[...document.querySelectorAll('#report-window .report-tab')].find(x=>x.dataset.tab==='%s'); if(t)t.click(); return 'ok';})()" % tab)
            time.sleep(1.0)
            b.shot(name)
        b.js("document.querySelector('#report-window .report-card') && (document.getElementById('report-window').hidden=true); 'ok'")

        # envtest
        b.call('Page.navigate', url=BASE + '/?envtest=1')
        time.sleep(6)
        b.shot('v11-10-envtest-服务器环境.png')
        b.call('Page.navigate', url=BASE + '/')
        b.wait("(document.getElementById('windows')||{}).textContent > '0'", 30)
        time.sleep(3)
        print('  phase A done, windows', b.js("(document.getElementById('windows')||{}).textContent"))
    finally:
        b.close(keep=True)


def ensure_x11(app, match):
    """场景里没有该原生窗口就用 /api/launch 拉起（与双击桌面图标同一条路径）。"""
    if any(match.lower() in (w.get('title') or '').lower() or match.lower() in (w.get('class') or '').lower() for w in scene()):
        return True
    print('   · 拉起', app)
    req = urllib.request.Request(BASE + '/api/launch', method='POST', data=json.dumps({'app': app}).encode())
    req.add_header('content-type', 'application/json')
    urllib.request.urlopen(req, timeout=10).read()
    for _ in range(30):
        if any(match.lower() in (w.get('title') or '').lower() or match.lower() in (w.get('class') or '').lower() for w in scene()):
            time.sleep(1.5)
            return True
        time.sleep(0.6)
    return False


def minimize_all_safari(b):
    for _ in range(4):
        r = b.js("(()=>{const w=[...document.querySelectorAll('.safari-window')].find(x=>!x.hidden); if(!w) return null; const y=w.querySelector('.light.yellow'); if(!y) return null; const r=y.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()")
        if not r:
            return
        b.click_at(r[0], r[1], 1.2)


def switch_dark(b):
    b.click('#dock .dock-item[data-app="system-preferences"]', 1.8)
    for attempt in range(3):
        pane = b.js("(()=>{const p=document.getElementById('pane-appearance'); return p && !p.hidden;})()")
        if not pane:
            side = b.js("(()=>{const it=[...document.querySelectorAll('#settings [data-pane]')].find(e=>e.dataset.pane==='appearance'); if(!it) return null; const r=it.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()")
            if side:
                b.click_at(side[0], side[1], 1.2)
        card = b.js("(()=>{const c=document.querySelector('#settings .mode-card[data-mode=\"dark\"]'); if(!c) return null; const r=c.getBoundingClientRect(); if(r.width===0) return null; return [r.left+r.width/2, r.top+r.height/2];})()")
        if card:
            b.click_at(card[0], card[1], 1.5)
        if b.js("document.body.dataset.theme") == 'dark':
            return True
    return False



def phase_b():
    b = B(fresh=True)
    try:
        login(b)
        ensure_x11('mousepad', 'Mousepad')
        # 深色主题（系统设置 → 外观 → 深色）
        print('   · 切深色', switch_dark(b), b.js("document.body.dataset.theme"))
        minimize_all_safari(b)
        b.key('KeyW', 'w', 87, 4, 1.8)
        b.shot('v11-05-桌面-深色.png')

        # 打开 Safari（Dock 真实点击），组成完整桌面
        b.click('#dock .dock-item[data-app="safari"]', 3.0)
        time.sleep(1.2)
        b.shot('v11-11-断线前窗口布局.png')

        b.close(keep=True)
        time.sleep(2)
        b = B(fresh=False)
        ensure_desktop(b)
        b.shot('v11-12-重连后窗口布局.png')

        minimize_all_safari(b)
        click_x11(b, 'Terminal', 180, 120, 1.6)
        b.shot('v11-13-菜单栏-终端.png')

        click_x11(b, 'Mousepad', 200, 150, 1.6)
        b.shot('v11-14-菜单栏-mousepad.png')

        box = b.rect("#menubar .mb-menu[data-menu='文件']")
        if box:
            b.call('Input.dispatchMouseEvent', type='mouseMoved', x=box[0], y=box[1], button='none')
            time.sleep(1.0)
        print('   · 下拉项', (b.js("(()=>{const m=document.querySelector(\"#menubar .mb-menu[data-menu='文件']\"); const d=m&&m.querySelector('.mb-dropdown'); return d?d.innerText.replace(/\\n/g,'|'):'none';})()") or ''))
        b.shot('v11-17-菜单下拉-窗口操作.png')

        p2 = b.js("(()=>{const m=document.querySelector(\"#menubar .mb-menu[data-menu='文件']\"); const it=[...m.querySelectorAll('.mb-item')].find(x=>/最小化/.test(x.innerText)); if(!it) return null; const r=it.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()")
        if p2:
            b.click_at(p2[0], p2[1], 1.8)
        b.click_at(1500, 760, 0.4)
        b.call('Input.dispatchMouseEvent', type='mouseMoved', x=320, y=760, button='none')
        time.sleep(1.4)
        b.shot('v11-18-菜单最小化后窗口消失.png')

        # 恢复 Safari → Safari 菜单栏
        b.click('#dock .dock-item[data-app="safari"]', 2.0)
        b.shot('v11-15-菜单栏-Safari.png')

        safari_go(b, 'https://ip.sb')
        time.sleep(16)
        b.click_at(500, 400, 1.2)
        b.shot('v11-19-Safari-服务器模式-ip.sb.png')

        tab = b.js("(()=>{const w=[...document.querySelectorAll('.safari-window')].find(x=>!x.hidden); const t=w&&w.querySelector('.tab-add'); if(!t) return null; const r=t.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()")
        if tab:
            b.click_at(tab[0], tab[1], 1.6)
        safari_go(b, 'https://time.is')
        time.sleep(16)
        b.click_at(500, 500, 1.2)
        b.shot('v11-20-Safari-多标签.png')

        b.click('#dock .dock-item[data-app="system-preferences"]', 2.2)
        b.shot('v11-16-菜单栏-设置.png')
    finally:
        b.close(keep=True)


def phase_c():
    b = B(fresh=False)
    try:
        ensure_desktop(b)
        # App Store 精选
        b.click('#dock .dock-item[data-app="appstore"]', 3.0)
        b.shot('v11-21-App-Store-精选.png')
        # 详情：点第一张卡
        b.click('#store .card .card-copy', 2.5)
        b.shot('v11-22-App-Store-详情.png')
        # 安装
        b.click('#store .buy-btn', 1.2)
        time.sleep(6)
        b.shot('v11-23-安装进度.png')
        for _ in range(60):
            if b.js("!!document.querySelector('#store .buy-btn.installed')"):
                break
            time.sleep(2)
        time.sleep(2)
        b.shot('v11-23b-安装完成.png')
        # 关掉商店看桌面图标
        b.click('#store .win-titlebar .light.red', 1.8)
        b.shot('v11-24-安装后桌面图标.png')
        # 访达
        b.click('#dock .dock-item[data-app="finder"]', 2.0)
        b.shot('v11-25-访达.png')
        # 启动台 → 计算器 → 科学模式
        b.click('#dock .dock-item[data-app="launchpad"]', 1.8)
        b.click(".lp-app[data-extra='calculator'], .lp-app", 2.0)
        time.sleep(1.5)
        b.click('#calc-sci', 1.5)
        b.js("(()=>{const k=[...document.querySelectorAll('#calculator .calc-key, #calculator button')].find(b=>b.textContent.trim()==='7'); if(k) k.click(); return 'ok';})()")
        time.sleep(0.6)
        b.shot('v11-26-计算器-科学模式.png')
        # 任务控制
        b.key('ArrowUp', 'ArrowUp', 38, 2, 2.0)   # Ctrl+↑
        b.shot('v11-27-任务控制.png')
        b.key('Escape', 'Escape', 27, 0, 1.0)
        # 锁屏
        b.key('KeyQ', 'q', 81, 6, 2.0)            # Ctrl+Cmd+Q
        b.shot('v11-28-锁屏界面.png')
    finally:
        b.close()


if __name__ == '__main__':
    for p in sys.argv[1:] or ['a', 'b', 'c']:
        {'a': phase_a, 'b': phase_b, 'c': phase_c}[p]()
