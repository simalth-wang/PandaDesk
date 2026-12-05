#!/usr/bin/env python3
"""v11 全 28 张 1920×1080 截图：单会话、真实登录、真实鼠标键盘。"""
import json, sys, time, os
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from shots_round2 import B, login, scene, click_x11, ensure_x11, BASE

SHOT_LOGIN = ('v11-01', 'v11-02', 'v11-03', 'v11-28')


def visible_windows(b):
    return b.js("""(()=>{const out=[];
      document.querySelectorAll('#windows .win, .safari-window').forEach(w=>{
        if(w.hidden) return; const r=w.getBoundingClientRect();
        if(r.width<50||r.height<50) return;
        out.push([w.className, Math.round(r.top)]);
      }); return out;})()""")


def close_all(b):
    """真实点红灯，逐个关掉所有 DOM 窗口（含重复的 Safari）。"""
    for _ in range(12):
        p = b.js("""(()=>{const list=[...document.querySelectorAll('#windows .win, .safari-window')]
          .filter(w=>!w.hidden && w.getBoundingClientRect().width>50);
          if(!list.length) return null;
          const w=list[list.length-1]; const red=w.querySelector('.light.red');
          if(!red) return null; const r=red.getBoundingClientRect();
          return [r.left+r.width/2, r.top+r.height/2];})()""")
        if not p:
            return
        b.click_at(p[0], p[1], 0.8)
        time.sleep(0.4)


def set_theme(b, mode):
    b.click('#dock .dock-item[data-app="system-preferences"]', 1.6)
    for _ in range(4):
        if b.js("document.body.dataset.theme") == mode:
            break
        pane = b.js("(()=>{const p=document.getElementById('pane-appearance'); return p && !p.hidden;})()")
        if not pane:
            side = b.js("""(()=>{const it=[...document.querySelectorAll('#settings [data-pane]')].find(e=>e.dataset.pane==='appearance');
              if(!it) return null; const r=it.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()""")
            if side:
                b.click_at(side[0], side[1], 1.0)
            continue
        card = b.js("""(()=>{const c=document.querySelector('#settings .mode-card[data-mode="%s"]');
          if(!c) return null; const r=c.getBoundingClientRect(); if(r.width===0) return null;
          return [r.left+r.width/2, r.top+r.height/2];})()""" % mode)
        if card:
            b.click_at(card[0], card[1], 1.2)
    ok = b.js("document.body.dataset.theme") == mode
    b.key('KeyW', 'w', 87, 4, 1.4)
    return ok


def reset_x11():
    import subprocess
    subprocess.run('pkill -x xterm; pkill -x mousepad', shell=True)
    time.sleep(2.0)
    ensure_x11('xterm', 'Terminal')
    ensure_x11('mousepad', 'Mousepad')
    time.sleep(1.0)


def shot(b, name):
    if not name.startswith(SHOT_LOGIN):
        if b.js("(document.getElementById('login-screen')||{}).hidden") is False:
            print('   ! 掉回登录页，重新登录', name)
            login(b)
            time.sleep(1.5)
    b.shot(name)


def apple_menu_item(b, text):
    """点 Apple 菜单，再点文本匹配的项。"""
    b.click('#menubar .apple', 0.8)
    p = b.js("""(()=>{const d=document.querySelector('#menubar .apple-dropdown, #menubar .apple + .mb-dropdown, #apple-menu');
      const root=d||document.querySelector('#menubar');
      const it=[...root.querySelectorAll('*')].filter(e=>e.children.length===0 && /%s/.test(e.textContent||''));
      if(!it.length) return null; const r=it[0].getBoundingClientRect(); if(r.width<5) return null;
      return [r.left+r.width/2, r.top+r.height/2];})()""" % text)
    if p:
        b.click_at(p[0], p[1], 1.4)
        return True
    print('   ! Apple 菜单项没找到:', text)
    return False


def open_safari(b):
    b.click('#dock .dock-item[data-app="safari"]', 2.6)
    time.sleep(1.0)


def safari_go(b, url, wait=16):
    inp = b.rect('.safari-window:not([hidden]) .safari-url') or b.rect('.safari-url')
    if not inp:
        print('   ! 没有地址栏')
        return
    b.click_at(inp[0], inp[1], 0.5)
    b.type_text(url)
    b.key('Return', 'Enter', 13, 0, 1.0)
    time.sleep(wait)


def main():
    b = B(fresh=True)
    try:
        time.sleep(1.1)
        b.shot('v11-01-开机进度.png')
        b.wait("(document.querySelector('#login-card')||{getBoundingClientRect:()=>({width:0})}).getBoundingClientRect().width > 300", 20)
        time.sleep(1.0)
        b.shot('v11-02-登录界面.png')
        b.click('#login-pass', 0.3)
        b.type_text('wrong-password')
        b.js("document.getElementById('login-form').requestSubmit(); 'ok'")
        time.sleep(0.2)
        b.shot('v11-03-密码错误抖动.png')
        b.js("document.getElementById('login-pass').value=''; 'ok'")
        login(b)
        print('   · 登录完成，窗口', b.js("(document.getElementById('windows')||{}).textContent"))

        # ---------- 04 浅色桌面 ----------
        close_all(b)
        print('   · 主题→light', set_theme(b, 'light'))
        reset_x11()
        open_safari(b)
        shot(b, 'v11-04-桌面-浅色.png')

        # ---------- 05 深色桌面 ----------
        print('   · 主题→dark', set_theme(b, 'dark'))
        close_all(b)
        reset_x11()
        shot(b, 'v11-05-桌面-深色.png')

        # ---------- 06–09 关于本机 / 系统报告 ----------
        if not apple_menu_item(b, '关于本机'):
            b.js("window.PandaUI.openAbout(); 'ok'")
            time.sleep(1.2)
        shot(b, 'v11-06-关于本机.png')
        b.click('#about-more', 1.6)
        shot(b, 'v11-07-系统报告-硬件.png')
        for tab, name in (('network', 'v11-08-系统报告-网络.png'), ('storage', 'v11-09-系统报告-存储.png')):
            pt = b.js("""(()=>{const t=[...document.querySelectorAll('#report-window .report-tab')].find(x=>x.dataset.tab==='%s');
              if(!t) return null; const r=t.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()""" % tab)
            if pt:
                b.click_at(pt[0], pt[1], 1.2)
            shot(b, name)
        close_all(b)

        # ---------- 10 envtest ----------
        b.call('Page.navigate', url=BASE + '/?envtest=1')
        time.sleep(7)
        b.shot('v11-10-envtest-服务器环境.png')
        b.call('Page.navigate', url=BASE + '/')
        b.wait("(document.getElementById('windows')||{}).textContent > '0'", 30)
        time.sleep(3)

        # ---------- 11/12 断线前 → 重连 ----------
        close_all(b)
        reset_x11()
        open_safari(b)
        shot(b, 'v11-11-断线前窗口布局.png')
        b.call('Page.reload', ignoreCache=False)
        b.wait("(document.getElementById('boot-screen')||{}).hidden", 30)
        if not b.wait("(document.getElementById('login-screen')||{}).hidden", 4):
            login(b)
        b.wait("(document.getElementById('windows')||{}).textContent > '0'", 30)
        time.sleep(4)
        shot(b, 'v11-12-重连后窗口布局.png')

        # ---------- 13–16 各 App 菜单栏 ----------
        click_x11(b, 'Terminal', 200, 120, 1.6)
        shot(b, 'v11-13-菜单栏-终端.png')
        click_x11(b, 'Mousepad', 220, 150, 1.6)
        shot(b, 'v11-14-菜单栏-mousepad.png')
        b.click('.safari-window:not([hidden]) .safari-url', 1.6) or b.js("window.focus && 0")
        shot(b, 'v11-15-菜单栏-Safari.png')
        b.click('#dock .dock-item[data-app="system-preferences"]', 2.0)
        shot(b, 'v11-16-菜单栏-设置.png')

        # ---------- 17/18 菜单下拉 + 最小化 ----------
        menu = b.js("""(()=>{const ms=[...document.querySelectorAll('#menubar .mb-menu')];
          const m=ms[1]||ms[0]; if(!m) return null; const r=m.getBoundingClientRect();
          return [r.left+r.width/2, r.top+r.height/2];})()""")
        if menu:
            b.call('Input.dispatchMouseEvent', type='mouseMoved', x=menu[0], y=menu[1], button='none')
            b.click_at(menu[0], menu[1], 1.2)
        print('   · 下拉项', b.js("""(()=>{const d=[...document.querySelectorAll('#menubar .mb-dropdown')].find(x=>x.getBoundingClientRect().height>10);
          return d?d.innerText.replace(/\\n/g,'|'):'none';})()"""))
        shot(b, 'v11-17-菜单下拉-窗口操作.png')
        mi = b.js("""(()=>{const d=[...document.querySelectorAll('#menubar .mb-dropdown')].find(x=>x.getBoundingClientRect().height>10);
          if(!d) return null; const it=[...d.querySelectorAll('.mb-item')].find(x=>/最小化/.test(x.innerText));
          if(!it) return null; const r=it.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()""")
        if mi:
            b.click_at(mi[0], mi[1], 1.8)
        b.click_at(1500, 780, 0.4)
        b.call('Input.dispatchMouseEvent', type='mouseMoved', x=700, y=800, button='none')
        time.sleep(1.4)
        shot(b, 'v11-18-菜单最小化后窗口消失.png')

        # ---------- 19/20 Safari ----------
        open_safari(b)
        shot(b, 'v11-15-菜单栏-Safari.png')
        safari_go(b, 'https://ip.sb', 18)
        b.click_at(560, 430, 1.0)
        shot(b, 'v11-19-Safari-服务器模式-ip.sb.png')
        at = b.js("""(()=>{const w=[...document.querySelectorAll('.safari-window')].find(x=>!x.hidden);
          const t=w&&w.querySelector('.tab-add'); if(!t) return null; const r=t.getBoundingClientRect();
          return [r.left+r.width/2, r.top+r.height/2];})()""")
        if at:
            b.click_at(at[0], at[1], 1.4)
        safari_go(b, 'https://time.is', 18)
        b.click_at(560, 460, 1.0)
        shot(b, 'v11-20-Safari-多标签.png')

        # ---------- 21–24 App Store ----------
        b.click('#dock .dock-item[data-app="appstore"]', 3.2)
        shot(b, 'v11-21-App-Store-精选.png')
        card = b.js("""(()=>{const c=document.querySelector('#store .card, #store .hero-card, #store .store-card');
          if(!c) return null; const r=c.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()""")
        if card:
            b.click_at(card[0], card[1], 2.6)
        shot(b, 'v11-22-App-Store-详情.png')
        buy = b.rect('#detail-buy') or b.rect('#store .buy-btn')
        if buy:
            b.click_at(buy[0], buy[1], 1.2)
        time.sleep(4)
        shot(b, 'v11-23-安装进度.png')
        for _ in range(90):
            if b.js("""(()=>{const x=document.getElementById('detail-buy'); return x && (/卸载|已安装|打开/.test(x.textContent)||x.classList.contains('installed'));})()"""):
                break
            time.sleep(2)
        close_all(b)
        time.sleep(1.6)
        shot(b, 'v11-24-安装后桌面图标.png')

        # ---------- 25 访达 ----------
        b.click('#dock .dock-item[data-app="finder"]', 2.4)
        shot(b, 'v11-25-访达.png')

        # ---------- 26 计算器科学模式 ----------
        b.click('#dock .dock-item[data-app="launchpad"]', 1.8)
        b.click(".lp-app[data-extra='calculator']", 2.4)
        time.sleep(1.2)
        if b.js("""(()=>{const p=document.getElementById('calc-sci-panel'); return p && !p.hidden;})()""") is False:
            b.click('#calc-sci', 1.4)
        for k in ('7', '×', '8'):
            pt = b.js("""(()=>{const b=[...document.querySelectorAll('#calculator button')].find(x=>x.textContent.trim()==='%s');
              if(!b) return null; const r=b.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()""" % k)
            if pt:
                b.click_at(pt[0], pt[1], 0.4)
        shot(b, 'v11-26-计算器-科学模式.png')

        # ---------- 27 任务控制 ----------
        b.key('ArrowUp', 'ArrowUp', 38, 2, 2.2)
        shot(b, 'v11-27-任务控制.png')
        b.key('Escape', 'Escape', 27, 0, 1.2)

        # ---------- 28 锁屏 ----------
        b.key('KeyQ', 'q', 81, 6, 2.2)
        b.shot('v11-28-锁屏界面.png')
        print('  all done, windows', b.js("(document.getElementById('windows')||{}).textContent"))
    finally:
        b.close(keep=True)


if __name__ == '__main__':
    main()
