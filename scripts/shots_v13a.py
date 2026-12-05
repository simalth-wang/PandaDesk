#!/usr/bin/env python3
"""v13-A：VS Code 真机六张（全窗/菜单栏/命令面板/交通灯 hover/黄灯最小化回 Dock/红灯退出）。"""
import json, os, subprocess, sys, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from shots_round2 import B, login, scene
from shots_v11 import close_all, shot


def win_of(cls):
    for w in scene(4):
        if (w.get('class') or '').lower().startswith(cls):
            return w
    return None


def lights(b, wid):
    v = b.js("JSON.stringify(window.__pdX11Lights && window.__pdX11Lights(%d))" % wid)
    if not v:
        return None
    return json.loads(v)['lights']


def menu_click(b, title):
    m = b.js("""(()=>{const m=[...document.querySelectorAll('#menubar .mb-menu')].find(x=>/%s/.test(x.innerText));
      if(!m) return null; const r=m.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()""" % title)
    if m:
        b.click_at(m[0], m[1], 0.9)
    return m


def click_raw(b, x, y, wait=1.0):
    """不先发 mouseMoved：避免 hover 把目标菜单的下拉换掉。"""
    for t in ('mousePressed', 'mouseReleased'):
        b.call('Input.dispatchMouseEvent', type=t, x=x, y=y, button='left', clickCount=1)
    time.sleep(wait)


def menu_item(b, text):
    return b.js("""(()=>{const d=[...document.querySelectorAll('#menubar .mb-dropdown')].find(x=>x.getBoundingClientRect().height>10);
      if(!d) return null; const it=[...d.querySelectorAll('.mb-item')].find(x=>/%s/.test(x.innerText));
      if(!it) return null; const r=it.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()""" % text)


def x11_map(win_id):
    subprocess.run('DISPLAY=:102 xdotool windowmap %d' % win_id, shell=True, capture_output=True)


def x11_type(text):
    subprocess.run('DISPLAY=:102 xdotool type --delay 25 %s' % json.dumps(text), shell=True, capture_output=True)
    subprocess.run('DISPLAY=:102 xdotool key Return', shell=True, capture_output=True)


def main():
    b = B(fresh=True)
    try:
        b.wait("(document.getElementById('boot-screen')||{}).hidden", 40)
        login(b)
        close_all(b)

        # 终端挪开：点它的黄灯最小化（真实交互）
        term = win_of('xterm')
        if term:
            lt = lights(b, term['id'])
            if lt:
                b.click_at(lt[1]['x'], lt[1]['y'], 1.5)
        code = win_of('code')
        print(' · code', code and (code['id'], code['x'], code['y'], code['w'], code['h']))
        if not code:
            raise SystemExit('no code window')
        b.click_at(code['x'] + 700, code['y'] + 500, 2.6)
        print(' · app-name', b.js("document.querySelector('#menubar .app-name')?.textContent"))
        print(' · menus', b.js("[...document.querySelectorAll('#menubar .mb-menu')].map(m=>m.innerText.trim()).join('|')"))
        shot(b, 'v13-01-VSCode-全窗与侧栏文件树.png')
        shot(b, 'v13-02-VSCode-顶部菜单栏.png')

        # 查看 → 命令面板…
        menu_click(b, '查看')
        it = menu_item(b, '命令面板')
        print(' · 命令面板项', bool(it))
        if it:
            click_raw(b, it[0], it[1], 1.2)
        time.sleep(1.8)
        print(' · minimized', b.js("JSON.stringify(window.__pdMin && window.__pdMin())"))
        print(' · 面板后 dropdown', b.js("document.querySelectorAll('#menubar .mb-dropdown').length"))
        # 命令面板是 X11 内的覆盖层，页面瓦片有时滞后；重载页面后整窗重取，
        # 保证截图与真实 X 画面一致（登录态在 localStorage，重载后自动恢复）。
        b.call('Page.reload')
        time.sleep(1.2)
        b.wait("(document.getElementById('boot-screen')||{}).hidden", 40)
        time.sleep(4.0)
        shot(b, 'v13-03-VSCode-命令面板.png')
        # 关面板走真实 X11 按键（页面键盘不转发到 X）
        subprocess.run("DISPLAY=:102 setsid xdotool key --clearmodifiers Escape", shell=True)
        time.sleep(1.2)


        lt = lights(b, code['id'])
        print(' · lights', lt)
        # 交通灯 hover：停在整组上
        b.call('Input.dispatchMouseEvent', type='mouseMoved', x=lt[0]['x'] - 3, y=lt[0]['y'], button='none')
        time.sleep(2.0)
        print(' · hint', b.js("(()=>{const h=document.getElementById('x11-light-hint');return h?h.style.display+'|'+getComputedStyle(h).fontSize:'none';})()"))
        print(' · light-size', b.js("JSON.stringify(window.__pdLight||null)"))
        shot(b, 'v13-04-VSCode-交通灯hover放大.png')
        b.call('Input.dispatchMouseEvent', type='mouseMoved', x=code['x'] + 700, y=code['y'] + 500, button='none')
        time.sleep(0.9)

        # 黄灯 → 最小化 → Dock 指示点
        b.click_at(lt[1]['x'], lt[1]['y'], 2.0)
        time.sleep(1.5)
        print(' · after-min windows', [(w['class']) for w in scene(3)])
        print(' · minimized-after', b.js("JSON.stringify(window.__pdMin && window.__pdMin())"))
        print(' · dock code', b.js("(()=>{const i=document.querySelector('.dock-item[data-x11app=\\\"code\\\"]');if(!i)return null;const r=i.getBoundingClientRect();return [r.left+r.width/2,r.top+r.height/2,i.className,getComputedStyle(i.querySelector('.dot')).opacity];})()"))
        shot(b, 'v13-05-VSCode-黄灯最小化-Dock指示点.png')

        dot = b.js("(()=>{const i=document.querySelector('.dock-item[data-x11app=\\\"code\\\"]');if(!i)return null;const r=i.getBoundingClientRect();return [r.left+r.width/2,r.top+r.height/2];})()")
        if dot:
            b.click_at(dot[0], dot[1], 3.5)
        code2 = win_of('code')
        print(' · restored', bool(code2))
        shot(b, 'v13-06-VSCode-点回恢复.png')

        # 红灯 → 真退出
        lt2 = lights(b, code2['id']) if code2 else None
        if lt2:
            b.click_at(lt2[0]['x'], lt2[0]['y'], 3.0)
        time.sleep(4.0)
        for _ in range(4):
            if subprocess.run('pgrep -c -f "/opt/vsc[o]de" || true', shell=True, capture_output=True, text=True).stdout.strip() in ('', '0'):
                break
            time.sleep(1.5)
        n = subprocess.run('pgrep -c -f "/opt/vsc[o]de" || echo 0', shell=True, capture_output=True, text=True).stdout.strip()
        print(' · pgrep -c', n)
        open('docs/shots/v13-vscode-pgrep.txt', 'w').write(
            subprocess.run('echo "$ pgrep -f /opt/vscode"; pgrep -af "/opt/vsc[o]de"; '
                           'echo "[exit=$?]"; echo "---"; pgrep -c -f "/opt/vsc[o]de" || echo "计数 0"',
                           shell=True, capture_output=True, text=True).stdout)

        # 终端回来，跑 pgrep 做实拍
        subprocess.run('pkill -x xterm', shell=True)
        time.sleep(1.5)
        subprocess.run('sudo -n -u pandadesk env DISPLAY=:102 setsid xterm -geometry 92x26+40+60 -fa Monospace -fs 12 -bg "#1e1e1e" -fg "#e6e6e6" >/dev/null 2>&1 &',
                       shell=True)
        time.sleep(4.5)
        b.call('Page.reload')
        time.sleep(1.4)
        b.wait("(document.getElementById('boot-screen')||{}).hidden", 40)
        time.sleep(3.5)
        t2 = win_of('xterm')
        print(' · new xterm', bool(t2))
        if t2:
            b.click_at(t2['x'] + 200, t2['y'] + 120, 1.4)
            x11_type('pgrep -f "/opt/vsc[o]de" && echo 仍在运行 || echo "pgrep 输出为空：VS Code 已退出"')
            x11_type('pgrep -c -f "/opt/vsc[o]de" ; echo "计数=$?"')
            time.sleep(1.5)
        shot(b, 'v13-07-红灯关闭后pgrep为空.png')
    finally:
        b.close(keep=True)


if __name__ == '__main__':
    main()
