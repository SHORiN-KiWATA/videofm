#!/bin/sh
# 编译并安装到当前用户的目录。
set -eu
cd "$(dirname "$0")"
cargo build --release
data="${XDG_DATA_HOME:-$HOME/.local/share}"
install -Dm755 target/release/videofm "$HOME/.local/bin/videofm"
install -Dm644 assets/videofm.desktop "$data/applications/videofm.desktop"
for size in 48 128 256 512; do
    install -Dm644 "assets/icons/$size.png" "$data/icons/hicolor/${size}x$size/apps/videofm.png"
done
echo "已安装，执行 videofm gui 打开界面"
