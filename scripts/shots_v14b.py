#!/usr/bin/env python3
"""登录后核对：用户名是否来自配置（系统设置/App Store），并出一张桌面截图。"""
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import shots_round2 as R2  # noqa: E402

BASE = os.environ.get('PDBASE', 'http://127.0.0.1:7788')
PASS = os.environ.get('PDPASS', 'pandadesk')
R2.BASE = BASE


def main() -> int:
    b = R2.B()
    try:
        b.wait("!!document.getElementById('login-pass') && !document.getElementById('login-screen').hidden", 45)
        b.click('#login-pass', 0.3)
        b.type_text(PASS)
        b.js("document.getElementById('login-form').requestSubmit()")
        print('token =', b.wait("!!localStorage.getItem('pandadesk-token')", 30))
        print('login hidden =', b.wait("document.getElementById('login-screen').hidden", 30))
        time.sleep(5)
        names = b.js("JSON.stringify(Array.from(document.querySelectorAll('[data-pd-user]')).map(e=>e.textContent))")
        print('data-pd-user =', names)
        b.shot('v14-12-桌面-用户名来自配置.png')
        # 打开系统设置里的用户页，确认全名同样是配置值
        b.js("window.PandaUI && window.PandaUI.setApp && window.PandaUI.setApp('settings')")
        time.sleep(2)
        b.shot('v14-13-系统设置-账户名来自配置.png')
    finally:
        b.close()
    return 0


if __name__ == '__main__':
    sys.exit(main())
