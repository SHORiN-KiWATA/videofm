#!/bin/sh
# 编译并打出发布用的压缩包，放在 target/dist。
set -eu
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
name="videofm-$version-linux-x86_64"
out="target/dist/$name"
cargo_home="${CARGO_HOME:-$HOME/.cargo}"
# 程序里不留编译机器上的路径
map="--remap-path-prefix=$cargo_home=/cargo --remap-path-prefix=$PWD=/src --remap-path-prefix=$(rustc --print sysroot)=/rust"
RUSTFLAGS="$map" CFLAGS="-ffile-prefix-map=$cargo_home=/cargo" CXXFLAGS="-ffile-prefix-map=$cargo_home=/cargo" \
    cargo build --release --locked --target x86_64-unknown-linux-gnu
rm -rf "$out"
mkdir -p "$out/icons"
install -m755 target/x86_64-unknown-linux-gnu/release/videofm "$out/videofm"
install -m644 LICENSE README.md assets/videofm.desktop "$out"
install -m644 assets/icons/*.png "$out/icons"
python3 scripts/licenses.py > "$out/THIRD-PARTY-LICENSES.txt"
tar -C target/dist --sort=name --owner=0 --group=0 --numeric-owner -czf "target/dist/$name.tar.gz" "$name"
(cd target/dist && sha256sum "$name.tar.gz" | tee "$name.tar.gz.sha256")
