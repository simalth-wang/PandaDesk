#!/usr/bin/env python3
"""v12 最终截图：访达 / Seti 图标 / VS Code 菜单与交通灯 / 分辨率 / 清晰度。"""
import sys, os, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from shots_round2 import B, login, scene
from shots_v11 import close_all, shot

def rect(b, sel):
    return b.js("(()=>{const e=document.querySelector(%s); if(!e) return null; const r=e.getBoundingClientRect(); if(r.width<2) return null; return [r.left+r.width/2, r.top+r.height/2];})()" % __import__('json').dumps(sel))

def main():
    b = B(fresh=True)
    try:
        b.wait("(document.getElementById('boot-screen')||{}).hidden", 30)
        login(b); close_all(b)

        b.click('#dock .dock-item[data-app="finder"]', 2.0)
        b.wait("!!document.querySelector('#finder-root .pf-path')", 20)
        r = rect(b, '#finder-root .pf-path'); b.click_at(r[0], r[1], 0.5)
        b.key('KeyA', 'a', 65, 2, 0.3)
        b.type_text('/usr/share/applic')
        time.sleep(0.9)
        shot(b, 'v12-01-访达-路径输入补全.png')
        b.key('Return', 'Enter', 13, 0, 2.2)
        shot(b, 'v12-02-访达-跳转应用程序目录.png')

        s = rect(b, '#finder-root .pf-search'); b.click_at(s[0], s[1], 0.4)
        b.type_text('desktop'); time.sleep(0.5)
        shot(b, 'v12-03-访达-懒搜索首批.png')
        time.sleep(2.8)
        shot(b, 'v12-04-访达-懒搜索深层追加.png')
        b.js("(()=>{const i=document.querySelector('#finder-root .pf-search'); i.value=''; i.dispatchEvent(new Event('input')); return 'ok';})()")
        b.key('Escape', 'Escape', 27, 0, 0.8)

        iv = rect(b, '#finder-root .pf-views [data-view="icons"]')
        if iv: b.click_at(iv[0], iv[1], 1.6)
        shot(b, 'v12-05-访达-图标视图- Seti.png')
        close_all(b)

        code = [w for w in scene() if (w.get('class') or '').lower().startswith('code')]
        w = code[0] if code else None
        if w:
            b.click_at(w['x'] + 60, w['y'] + 60, 1.8)
        shot(b, 'v12-06-VSCode-窗口与侧栏图标.png')
        shot(b, 'v12-07-VSCode-菜单栏.png')

        vm = b.js("""(()=>{const m=[...document.querySelectorAll('#menubar .mb-menu')].find(x=>/查看/.test(x.innerText));
          if(!m) return null; const r=m.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()""")
        if vm:
            b.click_at(vm[0], vm[1], 1.2)
            it = b.js("""(()=>{const d=[...document.querySelectorAll('#menubar .mb-dropdown')].find(x=>x.getBoundingClientRect().height>10);
              if(!d) return null; const it=[...d.querySelectorAll('.mb-item')].find(x=>/命令面板/.test(x.innerText));
              if(!it) return null; const r=it.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()""")
            if it: b.click_at(it[0], it[1], 2.6)
        shot(b, 'v12-08-VSCode-命令面板.png')
        b.key('Escape', 'Escape', 27, 0, 1.0)

        if w:
            b.call('Input.dispatchMouseEvent', type='mouseMoved', x=w['x'] + 30, y=w['y'] + 18, button='none')
            time.sleep(1.4)
        shot(b, 'v12-09-VSCode-交通灯hover.png')

        b.click('#dock .dock-item[data-app="system-preferences"]', 2.2)
        b.click("#settings [data-pane='displays']", 1.4)
        print(' · modes', b.js("(()=>{const s=document.getElementById('disp-modes'); return s?[...s.options].map(o=>o.textContent).join(','):'none';})()"))
        b.js("""(()=>{const s=document.getElementById('disp-modes'); const t=[...s.options].find(o=>/1440/.test(o.textContent));
          if(t){s.value=t.value; s.dispatchEvent(new Event('change',{bubbles:true}));} return s.value;})()""")
        time.sleep(7)
        shot(b, 'v12-10-分辨率-1440x900.png')
        q = rect(b, "#disp-quality [data-level='ultra']")
        if q: b.click_at(q[0], q[1], 2.0)
        time.sleep(1.5)
        shot(b, 'v12-11-清晰度-超清与带宽.png')
        b.js("""(()=>{const s=document.getElementById('disp-modes'); const t=[...s.options].find(o=>/1920/.test(o.textContent));
          if(t){s.value=t.value; s.dispatchEvent(new Event('change',{bubbles:true}));} return s.value;})()""")
        time.sleep(6)
        close_all(b)
        code = [x for x in scene() if (x.get('class') or '').lower().startswith('code')]
        if code:
            x = code[0]
            b.click_at(x['x'] + 27, x['y'] - 14, 0.5)
            b.call('Input.dispatchMouseEvent', type='mouseMoved', x=x['x'] + 27, y=x['y'] - 14, button='none')
            time.sleep(1.2)
            b.click_at(x['x'] + 27, x['y'] - 14, 1.8)
        time.sleep(1.6)
        shot(b, 'v12-12-红灯关闭VSCode后桌面.png')
    finally:
        b.close(keep=True)

if __name__ == '__main__':
    main()
