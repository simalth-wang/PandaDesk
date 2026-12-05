#!/usr/bin/env python3
"""v13-F：关于本机 vs /api/env?raw=1 原始 JSON 并排；下载安装页面。"""
import json, os, subprocess, sys, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from shots_round2 import B, login, scene
from shots_v11 import close_all, shot

def xterm_cmd(cmd, geo='96x30+40+60', wid_target=None):
    subprocess.run('DISPLAY=:102 setsid xterm -geometry %s -fa Monospace -fs 11 -bg "#111418" -fg "#d8ffd8" -e bash -c %s >/dev/null 2>&1 &'
                   % (geo, json.dumps(cmd)), shell=True)

b = B(fresh=True)
try:
    b.wait("(document.getElementById('boot-screen')||{}).hidden", 40)
    login(b)
    close_all(b)
    # 左：终端里 curl 原始 JSON
    xterm_cmd('clear; echo "$ curl -s localhost:7788/api/env?raw=1"; curl -s "localhost:7788/api/env?raw=1" | head -32; exec sleep 600',
              '68x34+40+60')
    time.sleep(3.0)
    b.call('Page.reload'); time.sleep(1.4)
    b.wait("(document.getElementById('boot-screen')||{}).hidden", 40)
    time.sleep(2.5)
    b.js("window.PandaUI && window.PandaUI.openAbout && window.PandaUI.openAbout()")
    time.sleep(2.0)
    print(' · about', b.js("!!document.querySelector('#about, .about-panel, #panel-about')"))
    shot(b, 'v13-08-关于本机与env原始JSON并排.png')
    # 下载页
    subprocess.run('DISPLAY=:102 setsid xterm -e true >/dev/null 2>&1', shell=True)
    print(' · downloads api', b.js("window.PandaDownloads ? 'yes' : 'no'"))
    b.js("window.PandaDownloads && window.PandaDownloads.open && window.PandaDownloads.open()")
    time.sleep(2.5)
    shot(b, 'v13-09-下载安装包页面.png')
finally:
    b.close(keep=True)
