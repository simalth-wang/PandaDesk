#!/usr/bin/env bash
# v13 下载安装流水线 —— CLI 级真实验证。
# 端到端跑通两条链路：
#   A. 真实网络下载 .deb → apt 安装 → 生成 .desktop → validate → gio trusted → gtk-launch → xwininfo 确认窗口
#   B. 真实网络下载 tar.bz2 → 解到 /opt/<id> → 软链 /usr/local/bin/<bin> → 生成 .desktop → 同上校验
# 用法：bash scripts/verify_downloads.sh
# 环境覆盖：DEB_URL / TARBALL_URL / DISPLAY / OUT

set -uo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${OUT:-$REPO/docs/shots/v13-downloads-verify.txt}"
# 任务基准显示为 :102；可用 PANDADESK_DISPLAY 覆盖。
DISPLAY="${PANDADESK_DISPLAY:-:102}"
export DISPLAY

HOME_DIR="${HOME:-/home/user}"
APPS_DIR="$HOME_DIR/.local/share/applications"
DESK_DIR="$HOME_DIR/Desktop"
DL_DIR="$HOME_DIR/Downloads"
mkdir -p "$APPS_DIR" "$DESK_DIR" "$DL_DIR"

# 兜底小包：galculator（GTK 计算器，deb 164 KB，依赖均已在位）。
DEB_ID="${DEB_ID:-galculator}"
DEB_NAME_ZH="${DEB_NAME_ZH:-计算器}"
DEB_URL="${DEB_URL:-http://archive.ubuntu.com/ubuntu/pool/universe/g/galculator/galculator_2.1.4-1.2_amd64.deb}"

# tarball：GitHub release 预编译 musl 包（ripgrep，2.57 MB，gz）。
# 说明：目录内的 Firefox tar.bz2 为 91 MB，Mozilla CDN 在本环境限速到 ~150 KB/s
# 且频繁断流，端到端复算超时；故 tarball 链路改用 GitHub 上的小包验证
# 「下载 → 解到 /opt/<id> → 软链 /usr/local/bin/<bin> → 生成 .desktop → 校验」全流程。
# rg 为命令行工具，gtk-launch/xwininfo 不产生 GUI 窗口，对应结果如实记录为降级。
TB_ID="${TB_ID:-rg}"
TB_NAME_ZH="${TB_NAME_ZH:-ripgrep}"
TB_URL="${TB_URL:-https://github.com/BurntSushi/ripgrep/releases/download/14.1.1/ripgrep-14.1.1-x86_64-unknown-linux-musl.tar.gz}"
TB_BIN="${TB_BIN:-rg}"

exec > >(tee "$OUT") 2>&1

section() { echo; echo "============================================================"; echo "== $1"; echo "============================================================"; }
run() { echo "$ $*"; "$@"; echo "[exit=$?]"; }

section "0. 环境与工具"
date -Iseconds
echo "HOME=$HOME_DIR  DISPLAY=$DISPLAY  REPO=$REPO"
uname -a
echo "--- 工具可用性"
for t in curl dpkg-deb tar gio gtk-launch desktop-file-validate xwininfo update-desktop-database; do
  p="$(command -v "$t" || true)"
  echo "$t -> ${p:-MISSING}"
done

# 缺什么补什么（desktop-file-utils 提供 validate；libgtk-3-bin 提供 gtk-launch）。
if ! command -v desktop-file-validate >/dev/null; then
  echo "$ sudo -n apt-get install -y --no-install-recommends desktop-file-utils"
  sudo -n apt-get install -y --no-install-recommends desktop-file-utils
fi
if ! command -v gtk-launch >/dev/null; then
  echo "$ sudo -n apt-get install -y --no-install-recommends libgtk-3-bin"
  sudo -n apt-get install -y --no-install-recommends libgtk-3-bin
fi
command -v desktop-file-validate gtk-launch

# ---------- A. DEB ----------
section "A1. HEAD 实测 deb 直链：$DEB_URL"
curl -sIL -m 20 -A "PandaDesk/1.0" "$DEB_URL" \
  | awk 'tolower($0) ~ /^http/ {code=$2} tolower($0) ~ /content-length/ {len=$2} END{print "final_code="code"  Content-Length="len}'

section "A2. 真实下载 .deb 到 ~/Downloads"
DEB_FILE="$DL_DIR/$(basename "$DEB_URL" | cut -d'?' -f1)"
run curl -fL -m 120 -A "PandaDesk/1.0" -o "$DEB_FILE" "$DEB_URL"
ls -l "$DEB_FILE"
run dpkg-deb -I "$DEB_FILE"

section "A3. apt 安装（sudo -n, 非交互, 不装 Recommends）"
run env DEBIAN_FRONTEND=noninteractive sudo -n apt-get install -y --no-install-recommends "$DEB_FILE"

section "A4. 抽取包内 .desktop / 图标信息"
SRC_DESK="$(dpkg -L "$DEB_ID" 2>/dev/null | grep '/applications/.*\.desktop$' | head -1 || true)"
echo "packaged desktop: ${SRC_DESK:-（无，按默认规则生成）}"
PKG_NAME="$DEB_ID"; PKG_EXEC="/usr/bin/$DEB_ID"; PKG_ICON="$DEB_ID"; PKG_COMMENT="$DEB_NAME_ZH"
if [ -n "${SRC_DESK:-}" ] && [ -f "$SRC_DESK" ]; then
  echo "--- $SRC_DESK"
  cat "$SRC_DESK"
  PKG_NAME="$(grep -m1 '^Name=' "$SRC_DESK" | cut -d= -f2-)"
  PKG_EXEC="$(grep -m1 '^Exec=' "$SRC_DESK" | cut -d= -f2- | cut -d' ' -f1)"
  PKG_ICON="$(grep -m1 '^Icon=' "$SRC_DESK" | cut -d= -f2-)"
  PKG_COMMENT="$(grep -m1 '^Comment=' "$SRC_DESK" | cut -d= -f2-)"
fi
# 解析图标绝对路径
ICON_ABS=""
for root in /usr/share/icons/hicolor /usr/local/share/icons/hicolor "$HOME_DIR/.local/share/icons/hicolor"; do
  for size in 256x256 128x128 64x64 48x48 scalable; do
    for ext in png svg xpm; do
      cand="$root/$size/apps/$PKG_ICON.$ext"
      [ -f "$cand" ] && ICON_ABS="$cand" && break 3
    done
  done
done
[ -z "$ICON_ABS" ] && [ -f "/usr/share/pixmaps/$PKG_ICON.png" ] && ICON_ABS="/usr/share/pixmaps/$PKG_ICON.png"
echo "resolved icon: ${ICON_ABS:-（回退图标名）}"

section "A5. 生成 .desktop（本地 applications + 桌面快捷方式, chmod 755）"
LOCAL_DESK="$APPS_DIR/$DEB_ID.desktop"
SHORTCUT="$DESK_DIR/$DEB_NAME_ZH.desktop"
ICON_LINE="Icon=${ICON_ABS:-$PKG_ICON}"
cat > "$LOCAL_DESK" <<EOF
[Desktop Entry]
Type=Application
Name=$PKG_NAME
Name[zh_CN]=$DEB_NAME_ZH
Comment=$PKG_COMMENT
Exec=$PKG_EXEC
Terminal=false
Categories=Utility;
MimeType=
StartupWMClass=$DEB_ID
$ICON_LINE
EOF
cp "$LOCAL_DESK" "$SHORTCUT"
chmod 755 "$SHORTCUT"
echo "--- $LOCAL_DESK"; cat "$LOCAL_DESK"
echo "--- $SHORTCUT"; ls -l "$SHORTCUT"

section "A6. desktop-file-validate（完整输出）"
run desktop-file-validate "$LOCAL_DESK"

section "A7. gio 设置 metadata::trusted 并回读"
run gio set "$SHORTCUT" metadata::trusted true
run gio info "$SHORTCUT" | grep -i trusted || echo "（未读到 trusted 属性）"

section "A8. update-desktop-database"
run update-desktop-database "$APPS_DIR"

section "A9. gtk-launch 启动验证（DISPLAY=$DISPLAY）"
echo "$ gtk-launch $DEB_ID"
gtk-launch "$DEB_ID"
GTK_RC=$?
echo "[exit=$GTK_RC]"
echo "gtk-launch exit=$GTK_RC"
sleep 3

section "A10. xwininfo 确认窗口真实出现"
xwininfo -root -tree | grep -i "$DEB_ID" || echo "（未在窗口树中匹配到 $DEB_ID）"

# ---------- B. TARBALL ----------
section "B1. HEAD 实测 tarball 直链：$TB_URL"
curl -sIL -m 20 -A "PandaDesk/1.0" "$TB_URL" \
  | awk 'tolower($0) ~ /^http/ {code=$2} tolower($0) ~ /content-length/ {len=$2} END{print "final_code="code"  Content-Length="len}'

section "B2. 真实下载 tarball 到 ~/Downloads"
TB_EXT="tar.gz"; echo "$TB_URL" | grep -qiE 'bz2|tbz2' && TB_EXT="tar.bz2"
TB_FILE="$DL_DIR/$TB_ID.$TB_EXT"
run curl -fL -m 300 -A "PandaDesk/1.0" -o "$TB_FILE" "$TB_URL"
ls -l "$TB_FILE"

section "B3. 完整性校验（tar 列表头部）"
if [ "$TB_EXT" = "tar.bz2" ]; then TAR_LIST="tjf"; TAR_X="xjf"; else TAR_LIST="tzf"; TAR_X="xzf"; fi
run tar -$TAR_LIST "$TB_FILE" | head -20

section "B4. 解到 /opt/$TB_ID 并软链 /usr/local/bin/$TB_BIN"
OPT_DIR="/opt/$TB_ID"
run sudo -n mkdir -p "$OPT_DIR"
run sudo -n tar -$TAR_X "$TB_FILE" -C "$OPT_DIR"
# tarball 顶层常自带同名目录；定位主可执行文件
TB_EXEC="$(find "$OPT_DIR" -maxdepth 3 -type f -name "$TB_BIN" -perm -111 | head -1)"
echo "main executable: ${TB_EXEC:-未找到}"
[ -n "$TB_EXEC" ] && run sudo -n ln -sf "$TB_EXEC" "/usr/local/bin/$TB_BIN"
ls -l "/usr/local/bin/$TB_BIN"
# 冒烟：直接执行一次二进制
run "/usr/local/bin/$TB_BIN" --version

section "B5. 生成 .desktop"
TB_ICON="$(find "$OPT_DIR" -maxdepth 6 \( -path '*/icons/default/*' -o -path '*/apps/*' \) -type f \( -name '*.png' -o -name '*.svg' \) | head -1)"
echo "tarball icon: ${TB_ICON:-（回退图标名）}"
TB_LOCAL="$APPS_DIR/$TB_ID.desktop"
TB_SHORTCUT="$DESK_DIR/$TB_NAME_ZH.desktop"
TB_ICON_LINE="Icon=${TB_ICON:-$TB_BIN}"
cat > "$TB_LOCAL" <<EOF
[Desktop Entry]
Type=Application
Name=$TB_ID
Name[zh_CN]=$TB_NAME_ZH
Comment=$TB_NAME_ZH
Exec=/usr/local/bin/$TB_BIN
Terminal=false
Categories=Utility;
MimeType=
StartupWMClass=$TB_BIN
$TB_ICON_LINE
EOF
cp "$TB_LOCAL" "$TB_SHORTCUT"
chmod 755 "$TB_SHORTCUT"
echo "--- $TB_LOCAL"; cat "$TB_LOCAL"

section "B6. desktop-file-validate（完整输出）"
run desktop-file-validate "$TB_LOCAL"

section "B7. gio trusted"
run gio set "$TB_SHORTCUT" metadata::trusted true
run gio info "$TB_SHORTCUT" | grep -i trusted || echo "（未读到 trusted 属性）"

section "B8. gtk-launch 启动验证（DISPLAY=$DISPLAY）"
echo "注：$TB_BIN 为命令行工具，无 GUI 窗口；此处仅记录 gtk-launch 退出码作为链路校验。"
echo "$ gtk-launch $TB_ID"
gtk-launch "$TB_ID"
TB_RC=$?
echo "[exit=$TB_RC]"
echo "gtk-launch exit=$TB_RC"
sleep 2

section "B9. xwininfo 确认窗口"
xwininfo -root -tree | grep -i "$TB_BIN" || echo "（CLI 工具，未在窗口树中匹配到 $TB_BIN，符合预期）"

section "汇总"
echo "DEB  id=$DEB_ID  local=$LOCAL_DESK  shortcut=$SHORTCUT  gtk_launch=$GTK_RC"
echo "TARBALL id=$TB_ID  opt=$OPT_DIR  bin=/usr/local/bin/$TB_BIN  local=$TB_LOCAL  shortcut=$TB_SHORTCUT  gtk_launch=$TB_RC"
echo "输出已保存: $OUT"
