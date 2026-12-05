import sys, time
sys.path.insert(0,'scripts')
from shots_round2 import B, login
from shots_v11 import close_all, shot
b=B(fresh=True)
try:
    b.wait("(document.getElementById('boot-screen')||{}).hidden",40)
    login(b); close_all(b)
    time.sleep(3.0)
    shot(b, 'v13-07-红灯关闭后pgrep为空.png')
finally:
    b.close(keep=True)
