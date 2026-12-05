#!/usr/bin/env python3
"""v11 分组截图：每组一个浏览器实例 + 真实登录，跑完即关。用法: python3 scripts/shots_v11b.py g1 g2 ..."""
import json, os, sys, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from shots_round2 import B, login, BASE, ensure_x11, click_x11
from shots_v11 import close_all, set_theme, shot, apple_menu_item, open_safari, safari_go, SHOT_LOGIN


def boot(b, login_needed=True):
    b.wait("(document.getElementById('boot-screen')||{}).hidden", 30)
    if login_needed:
        login(b)
    b.wait("(document.getElementById('windows')||{}).textContent > '0'", 30)
    time.sleep(2.5)


def g1(b):
    b.wait("(()=>{const e=document.getElementById('boot-screen'); return !!e && !e.hidden;})()", 20)
    time.sleep(0.9)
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
    close_all(b)
    set_theme(b, 'light')
    close_all(b)
    ensure_x11('mousepad', 'Mousepad')
    open_safari(b)
    time.sleep(1.0)
    shot(b, 'v11-04-桌面-浅色.png')


def g2(b):
    boot(b)
    close_all(b)
    print(' · dark', set_theme(b, 'dark'))
    close_all(b)
    ensure_x11('mousepad', 'Mousepad')
    open_safari(b)
    time.sleep(1.4)
    shot(b, 'v11-05-桌面-深色.png')


def g3(b):
    boot(b)
    close_all(b)
    if not apple_menu_item(b, '关于本机'):
        b.js("window.PandaUI.openAbout(); 'ok'")
        time.sleep(1.2)
    shot(b, 'v11-06-关于本机.png')
    b.click('#about-more', 1.8)
    shot(b, 'v11-07-系统报告-硬件.png')
    for tab, name in (('network', 'v11-08-系统报告-网络.png'), ('storage', 'v11-09-系统报告-存储.png')):
        pt = b.js("""(()=>{const t=[...document.querySelectorAll('#report-window .report-tab')].find(x=>x.dataset.tab==='%s');
          if(!t) return null; const r=t.getBoundingClientRect(); return [r.left+r.width/2, r.top+r.height/2];})()""" % tab)
        if pt:
            b.click_at(pt[0], pt[1], 1.2)
        shot(b, name)


def g4(b):
    boot(b)
    b.call('Page.navigate', url=BASE + '/?envtest=1')
    time.sleep(8)
    b.shot('v11-10-envtest-服务器环境.png')


def g5(b):
    boot(b)
    close_all(b)
    open_safari(b)
    b.click('#dock .dock-item[data-app="finder"]', 1.6)
    time.sleep(1.2)
    shot(b, 'v11-11-断线前窗口布局.png')
    b.call('Page.reload', ignoreCache=False)
    b.wait("(document.getElementById('boot-screen')||{}).hidden", 30)
    if not b.wait("(document.getElementById('login-screen')||{}).hidden", 4):
        login(b)
    b.wait("(document.getElementById('windows')||{}).textContent > '0'", 30)
    time.sleep(4)
    shot(b, 'v11-12-重连后窗口布局.png')


def g6(b):
    boot(b)
    close_all(b)
    ensure_x11('mousepad', 'Mousepad')
    time.sleep(1.6)
    click_x11(b, 'Terminal', 200, 120, 1.6)
    shot(b, 'v11-13-菜单栏-终端.png')
    click_x11(b, 'Mousepad', 220, 150, 1.6)
    shot(b, 'v11-14-菜单栏-mousepad.png')


def g7(b):
    boot(b)
    close_all(b)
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


def g8(b):
    boot(b)
    close_all(b)
    b.click('#dock .dock-item[data-app="system-preferences"]', 2.2)
    shot(b, 'v11-16-菜单栏-设置.png')
    menu = b.js("""(()=>{const ms=[...document.querySelectorAll('#menubar .mb-menu')];
      const m=ms[1]||ms[0]; if(!m) return null; const r=m.getBoundingClientRect();
      return [r.left+r.width/2, r.top+r.height/2];})()""")
    if menu:
        b.call('Input.dispatchMouseEvent', type='mouseMoved', x=menu[0], y=menu[1], button='none')
        b.click_at(menu[0], menu[1], 1.2)
    print(' · 下拉项', b.js("""(()=>{const d=[...document.querySelectorAll('#menubar .mb-dropdown')].find(x=>x.getBoundingClientRect().height>10);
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


def g9(b):
    boot(b)
    close_all(b)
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
    time.sleep(5)
    shot(b, 'v11-23-安装进度.png')
    for _ in range(90):
        if b.js("""(()=>{const x=document.getElementById('detail-buy');
          return x && (/卸载|已安装|打开/.test(x.textContent)||x.classList.contains('installed'));})()"""):
            break
        time.sleep(2)
    close_all(b)
    time.sleep(1.6)
    shot(b, 'v11-24-安装后桌面图标.png')


def g10(b):
    boot(b)
    close_all(b)
    b.click('#dock .dock-item[data-app="finder"]', 2.4)
    shot(b, 'v11-25-访达.png')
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
    b.key('ArrowUp', 'ArrowUp', 38, 2, 2.2)
    shot(b, 'v11-27-任务控制.png')
    b.key('Escape', 'Escape', 27, 0, 1.2)
    b.key('KeyQ', 'q', 81, 6, 2.2)
    b.shot('v11-28-锁屏界面.png')


GROUPS = {'g1': g1, 'g2': g2, 'g3': g3, 'g4': g4, 'g5': g5,
          'g6': g6, 'g7': g7, 'g8': g8, 'g9': g9, 'g10': g10}

if __name__ == '__main__':
    for name in sys.argv[1:] or list(GROUPS):
        port = int(os.environ.get('PDPORT', '9490')) + list(GROUPS).index(name)
        os.environ['PDPORT'] = str(port)
        import importlib, shots_round2
        importlib.reload(shots_round2)
        from shots_round2 import B
        b = B(fresh=True)
        try:
            print('==', name)
            GROUPS[name](b)
        except Exception as e:
            print('!!', name, type(e).__name__, e)
        finally:
            try:
                b.close(keep=False)
            except Exception:
                pass
