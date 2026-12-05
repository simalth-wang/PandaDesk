#!/usr/bin/env bash
# launch_vscode.sh — Launch VS Code inside the PandaDesk Xvfb session (:102) as pandadesk.
#
# Constraints honored:
#   - does NOT restart any PandaDesk service
#   - does NOT kill Xvfb
#   - does NOT touch crates/ or assets/
#   - real binary: /opt/vscode/code
#
# Writes the resolved VS Code main-process pid to /tmp/vscode.pid.
set -euo pipefail

DISPLAY_NUM=":102"
PD_USER="pandadesk"
CODE_BIN="/opt/vscode/code"
USER_DATA_DIR="/home/pandadesk/.vscode-pd"
PID_FILE="/tmp/vscode.pid"
LOG_FILE="/tmp/vscode-launch.log"
WINDOW_SIZE="1600,900"

sudo -n mkdir -p "$USER_DATA_DIR"
sudo -n chown -R "$PD_USER":"$PD_USER" "$USER_DATA_DIR" 2>/dev/null || true

: > "$PID_FILE"

sudo -n -u "$PD_USER" env DISPLAY="$DISPLAY_NUM" HOME="/home/$PD_USER" \
    "$CODE_BIN" \
    --no-sandbox \
    --disable-gpu \
    --disable-dev-shm-usage \
    --user-data-dir="$USER_DATA_DIR" \
    --window-size="$WINDOW_SIZE" \
    --force-device-scale-factor=1 \
    >"$LOG_FILE" 2>&1 &

LAUNCHER_PID=$!

# Resolve the real VS Code main process (the child that actually execs /opt/vscode/code).
CODE_PID=""
for _ in $(seq 1 30); do
    CODE_PID="$(pgrep -f '^/opt/vscode/code' | head -n1 || true)"
    if [ -n "$CODE_PID" ]; then
        break
    fi
    sleep 0.5
done

if [ -z "$CODE_PID" ]; then
    echo "ERROR: VS Code main process not found after launch; launcher pid=$LAUNCHER_PID" >&2
    echo "--- log tail ---" >&2
    tail -n 40 "$LOG_FILE" >&2 || true
    exit 1
fi

echo "$CODE_PID" > "$PID_FILE"
echo "VS Code launched"
echo "  launcher pid : $LAUNCHER_PID"
echo "  code pid     : $CODE_PID"
echo "  display      : $DISPLAY_NUM"
echo "  user         : $PD_USER"
echo "  pid file     : $PID_FILE"
echo "  log file     : $LOG_FILE"
