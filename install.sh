#!/bin/sh
# 编译并安装到当前用户的目录。
set -eu
cd "$(dirname "$0")"
cargo build --release
data="${XDG_DATA_HOME:-$HOME/.local/share}"
install -Dm755 target/release/ybfm "$HOME/.local/bin/ybfm"
install -Dm644 assets/ybfm.desktop "$data/applications/ybfm.desktop"
install -Dm644 assets/ybfm.svg "$data/icons/hicolor/scalable/apps/ybfm.svg"
echo "已安装，执行 ybfm gui 打开界面"
