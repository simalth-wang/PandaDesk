#!/usr/bin/env python3
"""v13-G：下载 → 自动安装 → 桌面快捷方式（真实进度截图）。"""
import json, os, subprocess, sys, time, urllib.request
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from shots_round2 import B, login
from shots_v11 import close_all, shot

b = B(fresh=True)
try:
    b.wait("(document.getElementById('boot-screen')||{}).hidden", 40)
    login(b)
    close_all(b)
    b.js("window.PandaDownloads.open()")
    time.sleep(2.0)
    # 点 GIMP 卡片上的“下载”
    p = b.js("""(()=>{const cards=[...document.querySelectorAll('#downloads .dl-card, #downloads .card, .dl-card')];
      const c=cards.find(x=>/GIMP/i.test(x.innerText));
      if(!c) return null; const btn=[...c.querySelectorAll('button')].find(x=>/下载/.test(x.innerText));
      if(!btn) return null; const r=btn.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()""")
    print(' · 下载按钮', p)
    if p:
        b.click_at(p[0], p[1], 1.0)
    time.sleep(3.0)
    shot(b, 'v13-10-下载进度.png')
    job = None
    for i in range(40):
        time.sleep(3)
        s = subprocess.run('curl -s localhost:7788/api/downloads/catalog >/dev/null; ls ~/Downloads/*.deb /home/pandadesk/Downloads/*.deb 2>/dev/null | wc -l',
                           shell=True, capture_output=True, text=True).stdout.strip()
        txt = b.js("(document.querySelector('#downloads')||{}).innerText||''")
        if '已安装' in txt or '完成' in txt:
            print(' · 完成 @', i)
            break
    shot(b, 'v13-11-下载完成与桌面快捷方式.png')
    print(' · 文本片段', (b.js("(document.querySelector('#downloads')||{}).innerText||''") or '')[:200].replace('\n', ' | '))
finally:
    b.close(keep=True)
