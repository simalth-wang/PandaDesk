#!/usr/bin/env python3
"""v13-C：命令面板（重载后整窗重取）+ 红灯退出后终端 pgrep 为空。"""
import json, os, subprocess, sys, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from shots_round2 import B, login, scene
from shots_v11 import close_all, shot


def win_of(cls):
    for w in scene(4):
        if (w.get('class') or '').lower().startswith(cls):
            return w
    return None


def x11_type(wid, text):
    subprocess.run('DISPLAY=:102 setsid xdotool type --window %d --delay 30 %s' % (wid, json.dumps(text)),
                   shell=True, capture_output=True)
    subprocess.run('DISPLAY=:102 setsid xdotool key --window %d Return' % wid, shell=True, capture_output=True)


b = B(fresh=True)
try:
    b.wait("(document.getElementById('boot-screen')||{}).hidden", 40)
    login(b)
    close_all(b)
    code = win_of('code')
    print(' · code', bool(code))
    if code:
        b.click_at(code['x'] + 700, code['y'] + 500, 2.6)
        m = b.js("""(()=>{const m=[...document.querySelectorAll('#menubar .mb-menu')].find(x=>/查看/.test(x.innerText));
          if(!m)return null;const r=m.getBoundingClientRect();return [r.left+r.width/2,r.top+r.height/2];})()""")
        b.click_at(m[0], m[1], 1.0)
        it = b.js("""(()=>{const d=[...document.querySelectorAll('#menubar .mb-dropdown')].find(x=>x.getBoundingClientRect().height>10);
          if(!d)return null;const it=[...d.querySelectorAll('.mb-item')].find(x=>/命令面板/.test(x.innerText));
          if(!it)return null;const r=it.getBoundingClientRect();return [r.left+r.width/2,r.top+r.height/2];})()""")
        print(' · item', bool(it))
        for t in ('mousePressed', 'mouseReleased'):
            b.call('Input.dispatchMouseEvent', type=t, x=it[0], y=it[1], button='left', clickCount=1)
        time.sleep(3.0)
        b.call('Page.reload')
        time.sleep(1.4)
        b.wait("(document.getElementById('boot-screen')||{}).hidden", 40)
        time.sleep(4.0)
        shot(b, 'v13-03-VSCode-命令面板.png')
        subprocess.run("DISPLAY=:102 setsid xdotool key --clearmodifiers Escape", shell=True)
        time.sleep(1.0)
        # 点红灯关闭
        lt = json.loads(b.js("JSON.stringify(window.__pdX11Lights(%d))" % code['id']) or '{}').get('lights')
        if lt:
            b.click_at(lt[0]['x'], lt[0]['y'], 3.0)
        time.sleep(4.0)
    pass
finally:
    b.close(keep=True)
