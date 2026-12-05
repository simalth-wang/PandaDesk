#!/usr/bin/env python3
"""v12 截图：访达路径/懒搜索、Seti 图标、VS Code 菜单与交通灯、分辨率、清晰度。"""
import json, os, sys, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from shots_round2 import B, login, BASE, scene, click_x11
from shots_v11 import close_all, set_theme, shot, open_safari

def finder(b):
    b.click('#dock .dock-item[data-app="finder"]', 2.0)
    b.wait("!!document.querySelector('#finder-root .pf-path')", 20)
    time.sleep(0.6)

def focus_code(b):
    for w in scene():
        if (w.get('class') or '').lower().startswith('code'):
            b.click_at(w['x'] + w['w'] - 60, w['y'] + 40, 1.6)
            return w
    return None

def main():
    b = B(fresh=True)
    try:
        b.wait("(document.getElementById('boot-screen')||{}).hidden", 30)
        login(b)
        close_all(b)

        # 01 路径输入 + 补全
        finder(b)
        inp = b.rect('#finder-root .pf-path')
        b.click_at(inp[0], inp[1], 0.4)
        b.key('KeyA', 'a', 65, 2, 0.3)
        b.type_text('/usr/share/applic')
        time.sleep(0.9)
        shot(b, 'v12-01-访达-路径输入补全.png')
        b.key('Return', 'Enter', 13, 0, 2.2)
        shot(b, 'v12-02-访达-跳转应用程序目录.png')

        # 03/04 懒搜索流式
        si = b.rect('#finder-root .pf-search')
        b.click_at(si[0], si[1], 0.4)
        b.type_text('desktop')
        time.sleep(0.45)
        shot(b, 'v12-03-访达-懒搜索首批.png')
        time.sleep(2.6)
        shot(b, 'v12-04-访达-懒搜索深层追加.png')
        b.js("(()=>{const i=document.querySelector('#finder-root .pf-search'); if(i){i.value=''; i.dispatchEvent(new Event('input'));} return 'ok';})()")
        b.key('Escape', 'Escape', 27, 0, 0.6)

        # 05 视图切换：图标网格
        iv = b.js("(()=>{const b2=document.querySelector('#finder-root .pf-views [data-view=\"icons\"]'); if(!b2) return null; const r=b2.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()")
        if iv:
            b.click_at(iv[0], iv[1], 1.4)
        time.sleep(0.8)
        shot(b, 'v12-05-访达-图标视图.png')
        lv = b.js("(()=>{const b2=document.querySelector('#finder-root .pf-views [data-view=\"list\"]'); if(!b2) return null; const r=b2.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()")
        if lv: b.click_at(lv[0], lv[1], 1.2)

        # 06 VS Code 窗口（侧栏 Seti 图标）
        code = focus_code(b)
        time.sleep(1.4)
        shot(b, 'v12-06-VSCode-窗口.png')

        # 07 VS Code 菜单栏
        shot(b, 'v12-07-VSCode-菜单栏.png')

        # 08 查看 → 命令面板
        vm = b.js("""(()=>{const m=[...document.querySelectorAll('#menubar .mb-menu')].find(x=>x.innerText.trim().startsWith('查看'));
          if(!m) return null; const r=m.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()""")
        if vm:
            b.click_at(vm[0], vm[1], 1.2)
            it = b.js("""(()=>{const d=[...document.querySelectorAll('#menubar .mb-dropdown')].find(x=>x.getBoundingClientRect().height>10);
              if(!d) return null; const it=[...d.querySelectorAll('.mb-item')].find(x=>/命令面板/.test(x.innerText));
              if(!it) return null; const r=it.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()""")
            if it:
                b.click_at(it[0], it[1], 2.4)
        shot(b, 'v12-08-VSCode-命令面板.png')

        # 09 交通灯 hover 放大
        if code:
            b.click_at(code['x'] + code['w'] - 120, code['y'] + 30, 1.0)
            b.call('Input.dispatchMouseEvent', type='mouseMoved', x=code['x'] + 30, y=code['y'] + 22, button='none')
            time.sleep(1.2)
        shot(b, 'v12-09-VSCode-交通灯hover.png')

        # 10 分辨率切换
        b.click('#dock .dock-item[data-app="system-preferences"]', 2.0)
        sel = b.js("""(()=>{const s=document.querySelector('#settings select[name="resolution"], #settings .res-select, #display-resolution');
          if(!s) return null; const r=s.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()""")
        if sel:
            b.click_at(sel[0], sel[1], 0.6)
        print(' · 分辨率控件', b.js("(()=>{const s=document.querySelector(\"#settings select[name='resolution'], #settings .res-select, #display-resolution\"); return s?[...s.options].map(o=>o.value).join(','):'none';})()"))
        b.js("""(()=>{const s=document.querySelector('#settings select[name="resolution"], #settings .res-select, #display-resolution');
          if(!s) return 'none'; const t=[...s.options].find(o=>/1440/.test(o.textContent)); if(t){s.value=t.value; s.dispatchEvent(new Event('change',{bubbles:true}));} return s.value;})()""")
        time.sleep(6)
        shot(b, 'v12-10-分辨率切换-1440x900.png')

        # 11 清晰度：超清 + 带宽
        q = b.js("""(()=>{const btns=[...document.querySelectorAll('#settings [data-quality], #settings .quality-btn, #settings .seg button')];
          const b2=btns.find(x=>/超清|ultra/.test((x.dataset.quality||'')+(x.textContent||''))); if(!b2) return null;
          const r=b2.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()""")
        if q:
            b.click_at(q[0], q[1], 2.0)
        shot(b, 'v12-11-清晰度-超清与带宽.png')

        # 12 点红灯关 VS Code
        b.click('#settings .win-titlebar .light.red', 1.2)
        focus_code(b) or None
        codewin = [w for w in scene() if (w.get('class') or '').lower().startswith('code')]
        if codewin:
            w = codewin[0]
            b.click_at(w['x'] + 27, w['y'] - 12, 0.4)
            b.call('Input.dispatchMouseEvent', type='mouseMoved', x=w['x'] + 27, y=w['y'] - 12, button='none')
            time.sleep(1.0)
            b.click_at(w['x'] + 27, w['y'] - 12, 1.6)
        time.sleep(1.4)
        shot(b, 'v12-12-红灯关闭VSCode后桌面.png')
    finally:
        b.close(keep=True)

if __name__ == '__main__':
    main()
