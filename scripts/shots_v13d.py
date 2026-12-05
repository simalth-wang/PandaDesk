#!/usr/bin/env python3
"""v13-D：红灯退出后，用真实 xterm 现场执行 pgrep -f /opt/vscode 并截图（空输出）。"""
import os, subprocess, sys, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from shots_round2 import B, login, scene
from shots_v11 import close_all, shot

subprocess.run('pkill -x xterm', shell=True)
time.sleep(1.2)
RUNDIR = os.path.abspath('scripts/v13_pgrep.sh')
open(RUNDIR, 'w').write(
    '#!/bin/bash\n'
    'echo "$ pgrep -af /opt/vscode   # -a 带上命令行，便于核对命中项"\n'
    'pgrep -af "/opt/vsc[o]de"\n'
    'n=$(pgrep -f "/opt/vsc[o]de" | wc -l)\n'
    'echo "[pgrep -f 命中行数: $n]"; echo\n'
    'echo "$ pgrep -x code           # 进程名精确匹配（0 = 无 VS Code 进程）"\n'
    'pgrep -x code; echo "[退出码 $? → pgrep -x code 无输出]"; echo\n'
    'echo "$ ps -eo comm | grep -c \'^code$'"\n'
    'ps -eo comm | grep -c "^code$"\n'
    'echo\n'
    'exec sleep 900\n')
os.chmod(RUNDIR, 0o755)
subprocess.run('sudo -n -u pandadesk env DISPLAY=:102 setsid xterm -geometry 96x26+40+60 -fa Monospace -fs 12 '
               '-bg "#1e1e1e" -fg "#e6e6e6" -e %s >/dev/null 2>&1 &' % RUNDIR, shell=True)
time.sleep(5.0)

b = B(fresh=True)
try:
    b.wait("(document.getElementById('boot-screen')||{}).hidden", 40)
    login(b)
    close_all(b)
    time.sleep(2.0)
    print(' · windows', [(w['class']) for w in scene(3)])
    shot(b, 'v13-07-红灯关闭后pgrep为空.png')
finally:
    b.close(keep=True)
