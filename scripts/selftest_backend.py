#!/usr/bin/env python3
"""后端自测：/api/env 真实性、鉴权、会话落盘与重连回灌。

用法: python3 scripts/selftest_backend.py
"""
import json, os, re, subprocess, sys, time, urllib.request, websocket

BASE = 'http://127.0.0.1:7788'
PASS, FAIL = [], []


def check(name, ok, detail=''):
    (PASS if ok else FAIL).append(name)
    print(('  ✔ ' if ok else '  ✘ ') + name + (': ' + str(detail) if detail else ''))


def get(path):
    with urllib.request.urlopen(BASE + path, timeout=10) as r:
        return json.loads(r.read())


def post(path, data):
    req = urllib.request.Request(BASE + path, method='POST', data=json.dumps(data).encode())
    req.add_header('content-type', 'application/json')
    try:
        with urllib.request.urlopen(req, timeout=10) as r:
            return r.status, json.loads(r.read())
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read())


def sh(cmd):
    return subprocess.run(cmd, shell=True, capture_output=True, text=True).stdout.strip()


print('[1] /api/env 真实性')
env = get('/api/env')
lscpu = sh("lscpu | grep 'Model name' | sed 's/.*: *//'")
check('cpu_model == lscpu', env['cpu_model'] == lscpu, f"{env['cpu_model']} / {lscpu}")
check('cpu_threads == nproc', env['cpu_threads'] == int(sh('nproc')), env['cpu_threads'])
check('mem_total ≈ MemTotal', abs(env['mem_total'] - int(sh("awk '/MemTotal/{print $2}' /proc/meminfo")) * 1024) < 10_000_000, env['mem_total'])
check('kernel == uname -r', env['kernel'] == sh('uname -r'), env['kernel'])
check('hostname == hostname', env['hostname'] == sh('hostname'), env['hostname'])
tz_env = os.environ.get('TZ', '')
tz_file = sh('cat /etc/timezone 2>/dev/null || true')
check('timezone 来自 TZ/系统配置', bool(env['timezone']) and ((tz_env and env['timezone'] == tz_env) or (tz_file and env['timezone'] in (tz_file, 'Asia/Shanghai'))),
      f"{env['timezone']} / TZ={tz_env} / /etc/timezone={tz_file} / date+%Z={sh('date +%Z')}")
disk_real = int(sh("df -B1 / | awk 'NR==2{print $2}'"))
check('disk_total == df', abs(env['disk_total'] - disk_real) < 200_000_000, env['disk_total'])
check('ip 是公网地址', bool(re.match(r'^\d+\.\d+\.\d+\.\d+$', env['ip'] or '')) and not env['ip'].startswith(('10.', '192.168.', '127.')), env['ip'])
check('chip_name 带宿主 CPU', '宿主' in env['chip_name'] and env['cpu_model'] in env['chip_name'], env['chip_name'])

print('[2] 鉴权')
code, body = post('/api/auth/login', {'user': 'simalth', 'password': 'pandadesk'})
check('正确密码 200', code == 200 and 'token' in body, code)
check('token 32 hex', bool(re.match(r'^[0-9a-f]{32}$', body.get('token', '')), ))
check('用户名回显 Simalth', body.get('user') == 'Simalth', body.get('user'))
code2, _ = post('/api/auth/login', {'user': 'simalth', 'password': 'wrong'})
check('错误密码 401', code2 == 401)
check('verify 有效', get('/api/auth/verify?token=' + body['token'])['ok'] is True)
check('verify 无效 false', get('/api/auth/verify?token=deadbeef')['ok'] is False)
tk = body['token']

print('[3] 会话落盘 + 断线重连')
state = {
    'windows': [
        {'app': 'finder', 'title': '访达', 'x': 120, 'y': 90, 'w': 700, 'h': 460, 'z': 1, 'minimized': False},
        {'app': 'settings', 'title': '系统设置', 'x': 900, 'y': 140, 'w': 620, 'h': 500, 'z': 2, 'minimized': False},
    ],
    'theme': 'dark',
    'icons': [{'app': 'appstore', 'name': 'App Store', 'x': 40, 'y': 40}],
    'safari': [{'url': 'https://ip.sb', 'title': 'ip.sb', 'active': True}],
    'dock': ['finder', 'safari', 'settings'],
    'active': 'settings',
}
ws = websocket.create_connection('ws://127.0.0.1:7788/ws', timeout=10, suppress_origin=True)
ws.send(json.dumps({'t': 'hello', 'viewport': [1920, 1080], 'dpr': 1.0, 'token': tk}))
first = None
for _ in range(20):
    m = json.loads(ws.recv())
    if m.get('t') == 'resume':
        first = m
        break
check('hello 后收到 resume', first is not None)
ws.send(json.dumps({'t': 'window_state', **state}))
time.sleep(1.2)
ws.close()
snap = os.path.expanduser('~/.pandadesk/session.json')
if not os.path.exists(snap):
    snap = '/home/pandadesk/.pandadesk/session.json'
check('session.json 已落盘', os.path.exists(snap), snap)
disk = json.load(open(snap))
check('落盘窗口数 2', len(disk.get('windows') or []) == 2, len(disk.get('windows') or []))
check('落盘主题 dark', disk.get('theme') == 'dark', disk.get('theme'))
check('落盘 Safari 标签', (disk.get('safari') or [{}])[0].get('url') == 'https://ip.sb')

ws2 = websocket.create_connection('ws://127.0.0.1:7788/ws', timeout=10, suppress_origin=True)
ws2.send(json.dumps({'t': 'hello', 'viewport': [1920, 1080], 'dpr': 1.0, 'token': tk}))
back = None
for _ in range(20):
    m = json.loads(ws2.recv())
    if m.get('t') == 'resume':
        back = m
        break
ws2.close()
check('重连回灌窗口 2 个', back and len(back['windows']) == 2, [w['title'] for w in (back or {}).get('windows', [])])
check('回灌几何一致', back and (back['windows'][0]['x'], back['windows'][0]['w']) == (120, 700))
check('回灌主题一致', back and back['theme'] == 'dark')

print(f'\n结果: {len(PASS)} 通过 / {len(FAIL)} 失败')
if FAIL:
    print('失败项:', FAIL)
    sys.exit(1)
