#!/usr/bin/env python3
"""v14 首次安装截图：三步向导（真实输入/点击）、完成态、登录页、桌面。

用法:
    PDSETUP=http://127.0.0.1:7788 python3 scripts/shots_v14.py
前提：服务处于"未初始化"的安装模式，且 PANDADESK_PASSWORD 为要设置的管理员密码。
"""
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import shots_round2 as R2  # noqa: E402

BASE = os.environ.get('PDSETUP', 'http://127.0.0.1:7788')
R2.BASE = BASE
OUT = 'docs/shots'
USER = os.environ.get('PDUSER', 'Simalth')
PASS = os.environ.get('PDSETUP_PASS', 'pandadesk')


def main() -> int:
    b = R2.B()
    try:
        b.wait("!!document.getElementById('f-username')", 20)
        time.sleep(1.2)
        b.shot('v14-01-安装向导-第1步-管理员账号.png')

        # 第 1 步：真实键入
        b.click('#f-username', 0.3)
        b.type_text(USER)
        b.click('#f-password', 0.3)
        b.type_text(PASS)
        b.click('#f-confirm', 0.3)
        b.type_text(PASS)
        time.sleep(0.6)
        print('step1 next enabled =', b.js("!document.getElementById('btn-next').disabled"))
        b.shot('v14-02-安装向导-第1步-已填写.png')

        b.click('#btn-next', 1.2)
        b.wait("!document.getElementById('panel-2').hidden", 8)
        b.shot('v14-03-安装向导-第2步-网络与TLS.png')

        # 第 2 步：公网域名 + 自签名证书（真实调用 openssl）
        b.click('#f-domain', 0.3)
        b.type_text('pandadesk.example.com')
        b.click('input[name=tls][value=selfsigned]', 0.4)
        b.js("document.querySelector('input[name=tls][value=selfsigned]').click()")
        time.sleep(0.4)
        b.click('#btn-gen', 3.5)
        time.sleep(2.0)
        print('selfsigned cert =', b.js("document.getElementById('f-cert-auto').value"))
        b.shot('v14-04-安装向导-第2步-自签名证书已生成.png')

        b.click('#btn-next', 1.2)
        b.wait("!document.getElementById('panel-3').hidden", 8)
        # 第 3 步：深色 + 2560x1440
        b.js("document.querySelector('input[name=theme][value=dark]').click()")
        b.js("(()=>{const s=document.getElementById('f-resolution'); s.value='2560x1440'; s.dispatchEvent(new Event('change',{bubbles:true}));})()")
        time.sleep(0.5)
        b.shot('v14-05-安装向导-第3步-外观.png')

        # 提交（真实点击）
        b.click('#btn-submit', 3.0)
        b.wait("!document.getElementById('done-panel').hidden", 15)
        time.sleep(0.8)
        b.shot('v14-06-安装向导-完成态-正在启动会话.png')

        # 轮询 /health，切到桌面模式后页面自己会跳转
        for i in range(40):
            try:
                body = b.js("fetch('/health',{cache:'no-store'}).then(r=>r.text()).then(t=>t).catch(()=>'ERR')")
                if body == 'ok':
                    break
            except Exception:
                pass
            time.sleep(1.5)
        print('health =', body)
        # 页面已 replace('/')，等登录页
        b.wait("!!document.getElementById('login-pass') && !document.getElementById('login-screen').hidden", 40)
        time.sleep(2.0)
        b.shot('v14-07-安装完成后-登录页.png')

        # 登录（只提交一次，避免双请求）
        b.click('#login-pass', 0.3)
        b.type_text(PASS)
        print('pass len =', b.js("document.getElementById('login-pass').value.length"))
        b.js("document.getElementById('login-form').requestSubmit()")
        print('token ok =', b.wait("!!localStorage.getItem('pandadesk-token')", 30))
        print('login hidden =', b.wait("document.getElementById('login-screen').hidden", 30))
        time.sleep(6)
        b.shot('v14-08-登录成功-进入桌面.png')
    finally:
        b.close()
    return 0


if __name__ == '__main__':
    sys.exit(main())
