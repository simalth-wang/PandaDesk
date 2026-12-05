#!/bin/bash
# 现场核对：VS Code 是否真的退干净。
echo '$ pgrep -f /opt/vscode'
pgrep -f '/opt/vsc[o]de'
echo "[退出码 $?]"
echo
echo '$ pgrep -x code'
pgrep -x code
echo "[退出码 $? —— 1 表示没有任何名为 code 的进程]"
echo
echo '$ ps -eo comm | grep -c "^code$"'
ps -eo comm | grep -c '^code$'
echo "[0 表示进程表里没有 code]"
exec sleep 900
