#!/usr/bin/env python3
import sys, os, time, subprocess
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from shots_round2 import B, login, scene
from shots_v11 import shot

def code_win():
    for w in scene():
        if (w.get('class') or '').lower().startswith('code'):
            return w
    return None

def main():
    b = B(fresh=True)
    try:
        b.wait("(document.getElementById('boot-screen')||{}).hidden", 30)
        login(b)
        # 关掉访达窗口（真实点红灯）
        for sel in ('#finder .lights .red',):
            p = b.rect(sel)
            if p: b.click_at(p[0], p[1], 1.0)
        w = code_win()
        print(' · code', w and (w['id'], w['x'], w['y'], w['w'], w['h']))
        if not w:
            return
        b.click_at(w['x'] + 80, w['y'] + 120, 1.8)
        shot(b, 'v12-06-VSCode-窗口与侧栏图标.png')
        shot(b, 'v12-07-VSCode-菜单栏.png')
        vm = b.js("""(()=>{const m=[...document.querySelectorAll('#menubar .mb-menu')].find(x=>/查看/.test(x.innerText));
          if(!m) return null; const r=m.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()""")
        print(' · 查看菜单', bool(vm), b.js("document.querySelector('#menubar .app-name')?.textContent"))
        if vm:
            b.click_at(vm[0], vm[1], 1.2)
            it = b.js("""(()=>{const d=[...document.querySelectorAll('#menubar .mb-dropdown')].find(x=>x.getBoundingClientRect().height>10);
              if(!d) return null; const it=[...d.querySelectorAll('.mb-item')].find(x=>/命令面板/.test(x.innerText));
              if(!it) return null; const r=it.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()""")
            if it: b.click_at(it[0], it[1], 3.0)
        shot(b, 'v12-08-VSCode-命令面板.png')
        b.key('Escape', 'Escape', 27, 0, 1.2)
        b.call('Input.dispatchMouseEvent', type='mouseMoved', x=w['x'] + 30, y=w['y'] + 18, button='none')
        time.sleep(1.5)
        shot(b, 'v12-09-VSCode-交通灯hover.png')
        # 点红灯 → 真退出
        b.click_at(w['x'] + 20, w['y'] - 14, 1.0)
        time.sleep(2.0)
        out = subprocess.run(['bash','-lc','pgrep -af /opt/vscode | head -5; echo ---; pgrep -c -f /opt/vscode || true'], capture_output=True, text=True).stdout
        open('docs/shots/v12-vscode-pgrep.txt','w').write(out)
        print(' · pgrep', out.replace('\n',' | ')[:200])
        time.sleep(1.2)
        shot(b, 'v12-12-红灯关闭VSCode后桌面.png')
    finally:
        b.close(keep=True)

if __name__ == '__main__':
    main()
