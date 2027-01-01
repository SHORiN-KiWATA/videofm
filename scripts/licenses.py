#!/usr/bin/env python3
"""汇总编译进程序的第三方库的许可证，输出到标准输出。"""
import glob
import json
import os
import subprocess

NAMES = ("LICEN", "COPYING", "NOTICE", "OFL", "UNLICENSE")
TARGET = "x86_64-unknown-linux-gnu"
meta = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", TARGET]))
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
packages = {p["id"]: p for p in meta["packages"]}

# 只算编译进去的，不算测试和构建时用的
todo = [i for i in meta["workspace_members"] if packages[i]["name"] == "videofm"]
used = set()
while todo:
    node = todo.pop()
    if node in used:
        continue
    used.add(node)
    for dep in nodes[node]["deps"]:
        if any(k["kind"] is None for k in dep["dep_kinds"]):
            todo.append(dep["pkg"])

texts, lines, bare = {}, [], []
for p in sorted((packages[i] for i in used), key=lambda p: (p["name"], p["version"])):
    if not p["source"]:
        continue
    name = f'{p["name"]} {p["version"]}'
    lines.append(f'{name}  {p["license"]}  https://crates.io/crates/{p["name"]}/{p["version"]}')
    root = os.path.dirname(p["manifest_path"])
    files = [f for f in glob.glob(root + "/**/*", recursive=True)
             if os.path.isfile(f) and os.path.basename(f).upper().startswith(NAMES)]
    if not files:
        bare.append(f'{name}  {p["license"]}  {", ".join(p["authors"])}')
    for f in sorted(files):
        text = open(f, encoding="utf-8", errors="replace").read().strip()
        texts.setdefault(text, []).append(f"{name}: {os.path.relpath(f, root)}")

rule = "=" * 78
print("videofm is MIT licensed. The binary also contains the libraries below, under their own")
print("licenses. Their source code, unmodified, is at the addresses listed. The Rust standard")
print("library is licensed MIT OR Apache-2.0.\n")
print("\n".join(lines))
print(f"\n{rule}\nThese ship no license file. The MIT and Apache-2.0 texts below apply to them.\n")
print("\n".join(bare))
for text, names in texts.items():
    print(f"\n{rule}\n" + "\n".join(names) + f"\n{rule}\n\n{text}")
