#!/usr/bin/env python3
"""五块功能的端到端验收：真服务、真 CDP、真截图。

用法:
  python3 scripts/verify.py login about report menu envtest reconnect lock all
"""
import base64, json, os, shutil, subprocess, sys, time, urllib.request
import websocket

BASE = 'http://127.0.0.1:7788'
PORT = int(os.environ.get('PDPORT', '9342'))
OUTDIR = 'docs/shots'
PROFILE = os.path.abspath('.cdp-verify-%d' % PORT)


def api(path, data=None):
    req = urllib.request.Request(BASE + path, method='POST' if data else 'GET')
    if data:
        req.add_header('content-type', 'application/json')
        req.data = json.dumps(data).encode()
    with urllib.request.urlopen(req, timeout=10) as r:
        return json.loads(r.read())


def token():
    return api('/api/auth/login', {'user': 'Simalth', 'password': os.environ.get('PANDADESK_PASSWORD', 'pandadesk')})['token']


class Browser:
    def __init__(self, url, fresh=True):
        if fresh:
            shutil.rmtree(PROFILE, ignore_errors=True)
        self.proc = subprocess.Popen(
            ['chromium', '--headless=new', '--no-sandbox', '--use-angle=swiftshader',
             '--enable-unsafe-swiftshader', '--hide-scrollbars', '--force-device-scale-factor=1',
             f'--user-data-dir={PROFILE}', '--no-first-run', '--remote-allow-origins=*',
             '--window-size=1600,1000', f'--remote-debugging-port={PORT}', url],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        target, _ = self._wait_target()
        self.ws = websocket.create_connection(target['webSocketDebuggerUrl'], timeout=30, suppress_origin=True)
        self.seq = 0

    def _wait_target(self):
        for _ in range(80):
            try:
                pages = [x for x in json.load(urllib.request.urlopen(f'http://127.0.0.1:{PORT}/json/list', timeout=1))
                         if x['type'] == 'page']
                http = [x for x in pages if x.get('url', '').startswith('http')]
                if http:
                    return http[0], pages
            except Exception:
                pass
            time.sleep(0.3)
        raise SystemExit('chromium 没起来')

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

    def shot(self, name):
        os.makedirs(OUTDIR, exist_ok=True)
        data = self.call('Page.captureScreenshot', format='png')['data']
        path = os.path.join(OUTDIR, name)
        open(path, 'wb').write(base64.b64decode(data))
        print('  →', path)

    def wait(self, expr, secs=12):
        for _ in range(int(secs * 4)):
            if self.js(expr):
                return True
            time.sleep(0.25)
        return False

    def close(self, keep=False):
        try:
            self.ws.close()
        except Exception:
            pass
        try:
            os.killpg(os.getpgid(self.proc.pid), 9)
        except Exception:
            pass
        time.sleep(0.8)
        if not keep:
            shutil.rmtree(PROFILE, ignore_errors=True)


def login(b, tk):
    """真登录：填密码 + 提交表单，等桌面出现。"""
    b.wait("(document.getElementById('boot-screen')||{}).hidden", 20)
    b.wait("(document.querySelector('#login-card')||{getBoundingClientRect:()=>({width:0})}).getBoundingClientRect().width > 300", 12)
    b.js("(()=>{const i=document.getElementById('login-pass'); i.value=%s; i.dispatchEvent(new Event('input',{bubbles:true})); document.getElementById('login-form').requestSubmit(); return 'x';})()" % json.dumps(os.environ.get('PANDADESK_PASSWORD','pandadesk')))
    b.wait("(document.getElementById('login-screen')||{}).hidden", 20)
    b.wait("(document.getElementById('windows')||{}).textContent > '0'", 25)
    time.sleep(2.5)


def run(stage):
    tk = token()
    print(f'[{stage}] token {tk[:8]}…')
    b = Browser(BASE + '/')
    try:
        if stage == 'login':
            time.sleep(9)
            b.shot('v1-login.png')
            # 错误密码：抖动 + 红描边
            b.js("(()=>{const i=document.getElementById('login-pass'); i.value='wrongpass'; i.dispatchEvent(new Event('input',{bubbles:true})); document.getElementById('login-form').requestSubmit(); return 'x';})()")
            time.sleep(0.9)
            b.shot('v1b-login-error.png')
            print('  error msg:', b.js("(()=>{const e=document.querySelector('#login-screen .login-error,#login-screen .pds-error');return e?e.innerText:null})()"))
            b.js("document.getElementById('login-pass').value=''; 'x'")
            # 正确密码真登录
            b.js("(()=>{const i=document.getElementById('login-pass'); i.value=%s; i.dispatchEvent(new Event('input',{bubbles:true})); document.getElementById('login-form').requestSubmit(); return 'x';})()" % json.dumps(os.environ.get('PANDADESK_PASSWORD','pandadesk')))
            okpwd = b.wait("(document.getElementById('login-screen')||{}).hidden", 20)
            print('  login accepted:', okpwd)
            print('  token stored:', bool(b.js("localStorage.getItem('pandadesk-token')")))
            b.wait("(document.getElementById('windows')||{}).textContent > '0'", 25)
            time.sleep(2.5)
            print('  windows after login:', b.js("(document.getElementById('windows')||{}).textContent"))
            b.shot('v2-desktop.png')
            print('  login visible:', b.js("!document.getElementById('login-screen').hidden"))
            b.js("document.getElementById('login-screen').hidden")  # 占位
            pw = b.js("(()=>{const i=document.querySelector('#login-screen input[type=password]');return i?i.id:null})()")
            print('  password input:', pw)

        elif stage == 'desktop':
            b.wait("document.getElementById('boot-screen') && document.getElementById('boot-screen').hidden")
            login(b, tk)
            print('  windows:', b.js("(document.getElementById('windows')||{}).textContent"))
            b.shot('v2-desktop.png')

        elif stage == 'about':
            login(b, tk)
            b.js("window.PandaUI.openAbout(); 'ok'")
            time.sleep(1.2)
            b.shot('v3-about.png')
            print('  about text:', (b.js("document.getElementById('about-panel').innerText") or '')[:200].replace('\n', ' | '))
            b.js("window.PandaUI.openReport(); 'ok'")
            time.sleep(1.2)
            b.shot('v4-report.png')
            print('  report text:', (b.js("document.getElementById('report-window').innerText") or '')[:300].replace('\n', ' | '))

        elif stage == 'menu':
            login(b, tk)
            def click(x, y, wait=1.2):
                b.call('Input.dispatchMouseEvent', type='mouseMoved', x=x, y=y, button='none')
                b.call('Input.dispatchMouseEvent', type='mousePressed', x=x, y=y, button='left', clickCount=1)
                b.call('Input.dispatchMouseEvent', type='mouseReleased', x=x, y=y, button='left', clickCount=1)
                time.sleep(wait)

            click(105, 250)   # 终端窗口内部
            mb1 = (b.js("document.querySelector('#menubar').innerText") or '').split('\n')
            print('  terminal menubar:', '|'.join(mb1[:7]))
            b.shot('v5-menu-terminal.png')
            click(175, 115)   # Safari 黄灯：最小化
            click(575, 410)   # Mousepad 窗口内部
            mb2 = (b.js("document.querySelector('#menubar').innerText") or '').split('\n')
            print('  mousepad menubar:', '|'.join(mb2[:8]))
            b.shot('v6-menu-mousepad.png')
            # hover 展开「窗口」菜单
            print('  menus:', b.js("[...document.querySelectorAll('#menubar .mb-menu')].map(e=>JSON.stringify(e.dataset.menu)).join(' / ')"))
            box = b.js("(()=>{const m=[...document.querySelectorAll('#menubar .mb-menu')].find(e=>e.dataset.menu==='文件'); if(!m) return null; const r=m.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()")
            if box:
                b.call('Input.dispatchMouseEvent', type='mouseMoved', x=box[0], y=box[1], button='none')
                time.sleep(1.0)
                items = b.js("(()=>{const m=[...document.querySelectorAll('#menubar .mb-menu')].find(e=>e.dataset.menu==='文件'); const d=m&&m.querySelector('.mb-dropdown'); return d?d.innerText.replace(/\\n/g,'|'):'CLOSED';})()")
                print('  window menu items:', items)
                b.shot('v6c-menu-dropdown.png')
                # 点「最小化」真实执行
                pos = b.js("(()=>{const m=[...document.querySelectorAll('#menubar .mb-menu')].find(e=>e.dataset.menu==='文件'); const it=[...m.querySelectorAll('.mb-item')].find(x=>/最小化/.test(x.innerText)); if(!it) return null; const r=it.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()")
                before = b.js("(document.getElementById('windows')||{}).textContent")
                if pos:
                    click(pos[0], pos[1], 1.6)
                after = b.js("(document.getElementById('windows')||{}).textContent")
                print('  minimize via menu:', before, '->', after)
                b.shot('v6d-menu-minimized.png')

        elif stage == 'safari':
            login(b, tk)
            # 打开 Safari（Dock 第一排第 3 个）
            box = b.js("(()=>{const d=[...document.querySelectorAll('#dock .dock-item,#dock button,#dock a')].find(e=>/safari/i.test(e.innerText||e.dataset.app||e.getAttribute('aria-label')||'')); if(!d) return null; const r=d.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()")
            print('  safari dock box:', box)
            if box:
                b.call('Input.dispatchMouseEvent', type='mouseMoved', x=box[0], y=box[1], button='none')
                for t in ('mousePressed', 'mouseReleased'):
                    b.call('Input.dispatchMouseEvent', type=t, x=box[0], y=box[1], button='left', clickCount=1)
                time.sleep(2.5)
            print('  safari windows:', b.js("typeof safariWindows!=='undefined'"))
            b.js("(()=>{const i=document.querySelector('.safari-window input.url, .safari-window input[type=text]'); if(!i) return 'no-input'; i.value='https://ip.sb'; i.dispatchEvent(new Event('input',{bubbles:true})); i.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',code:'Enter',bubbles:true})); return i.value;})()")
            time.sleep(12)
            print('  serverSide shot:', b.js("(()=>{const s=document.querySelector('.safari-window img.safari-shot'); return s? (s.hidden?'hidden':'visible src='+s.src.slice(0,40)) : 'none';})()"))
            b.shot('v10-safari-server-side.png')

        elif stage == 'report-tabs':
            login(b, tk)
            b.js("window.PandaUI.openReport(); 'ok'")
            time.sleep(1.0)
            for tab, name in (('network', 'v4b-report-network.png'), ('software', 'v4c-report-software.png'), ('storage', 'v4d-report-storage.png')):
                b.js("(()=>{const t=[...document.querySelectorAll('#report-window .report-tab')].find(x=>x.dataset.tab==='%s'); if(t) t.click(); return 'ok';})()" % tab)
                time.sleep(0.9)
                b.shot(name)
                print('  %s:' % tab, (b.js("document.getElementById('report-rows').innerText") or '').replace('\n', ' | ')[:180])

        elif stage == 'envtest':
            b.call('Page.navigate', url=BASE + '/?envtest=1')
            time.sleep(4)
            b.shot('v6-envtest.png')
            print('  envtest text:', (b.js("document.getElementById('envtest-page').innerText") or '')[:260].replace('\n', ' | '))

        elif stage == 'lock':
            login(b, tk)
            b.js("window.PandaUI.lock(); 'ok'")
            time.sleep(1.2)
            b.shot('v7-lock.png')

        elif stage == 'reconnect':
            login(b, tk)
            sig1 = b.js("(()=>{const els=[...document.querySelectorAll('.desk-window')];return JSON.stringify(els.map(e=>({id:e.id,x:e.style.left,y:e.style.top,w:e.style.width,h:e.style.height,z:e.style.zIndex})));})()")
            print('  before:', sig1)
            b.shot('v8-before-reconnect.png')
            b.close(keep=True)
            time.sleep(3)
            b = Browser(BASE + '/', fresh=False)
            b.call('Page.reload')
            b.wait("(document.getElementById('windows')||{}).textContent > '0'", 25)
            time.sleep(3)
            sig2 = b.js("(()=>{const els=[...document.querySelectorAll('.desk-window')];return JSON.stringify(els.map(e=>({id:e.id,x:e.style.left,y:e.style.top,w:e.style.width,h:e.style.height,z:e.style.zIndex})));})()")
            print('  after :', sig2)
            print('  same  :', sig1 == sig2)
            b.shot('v9-after-reconnect.png')

        elif stage == 'all':
            pass
    finally:
        if b and b.proc.poll() is None:
            b.close()


if __name__ == '__main__':
    for s in sys.argv[1:]:
        run(s)
