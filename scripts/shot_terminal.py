#!/usr/bin/env python3
"""在真实 X 终端里跑命令并截图（不是拼接文本，是 X 服务器截屏）。

用法:
    python3 scripts/shot_terminal.py <display> <out.png> <宽度x高度+xy> -- <shell 命令>
例:
    python3 scripts/shot_terminal.py :102 docs/shots/x.png 1100x620+40+40 -- ./target/debug/pandadesk doctor
"""
import os
import subprocess
import sys
import time

def main() -> int:
    args = sys.argv[1:]
    if '--' not in args:
        print(__doc__)
        return 2
    split = args.index('--')
    display, out, geom = args[:3]
    command = args[split + 1:]

    # 把命令写进临时脚本，避免引号地狱
    script = '/tmp/pd-term-%d.sh' % os.getpid()
    with open(script, 'w') as fh:
        fh.write('#!/bin/bash\n')
        fh.write('cd %s\n' % os.getcwd())
        fh.write('clear\n')
        fh.write(' '.join(command) + '\n')
        fh.write('echo\necho "[命令结束，窗口保持以便截图]"\n')
        fh.write('sleep 600\n')
    os.chmod(script, 0o755)

    env = dict(os.environ, DISPLAY=display)
    proc = subprocess.Popen(
        ['xterm', '-geometry', '120x34', '-fa', 'DejaVu Sans Mono', '-fs', '13',
         '-bg', '#1d1f21', '-fg', '#e6e6e6', '-title', 'pandadesk-verify',
         '-e', 'bash', script],
        env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(4)
    # 按窗口类找 xterm（bash 的 PROMPT_COMMAND 会改标题，不能按标题找）
    found = subprocess.run(['xdotool', 'search', '--class', 'xterm'],
                           env=env, capture_output=True, text=True)
    ids = [x for x in found.stdout.split() if x.strip()]
    if ids:
        subprocess.run(['import', '-window', ids[-1], out], env=env)
    else:
        subprocess.run(['import', '-window', 'root', '-crop', geom, out], env=env)
    print('saved', out, os.path.getsize(out) if os.path.exists(out) else 'MISSING')
    # 结束 xterm
    if ids:
        subprocess.run(['xdotool', 'windowkill', ids[-1]], env=env)
    proc.terminate()
    try:
        os.remove(script)
    except OSError:
        pass
    return 0


if __name__ == '__main__':
    sys.exit(main())
