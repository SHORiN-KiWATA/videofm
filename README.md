# YBFM

按关键词从 Bilibili 和 YouTube 随机播放音乐。没有播放列表，给一个关键词就一直放下去。

- 安装：`./install.sh`，需要 Rust 和 mpv；听 YouTube 还需要 yt-dlp
- 打开界面：`ybfm gui`；命令行用法：`ybfm help`；给 AI Agent 的说明：`ybfm guide`
- 关掉窗口后继续播放，`ybfm quit` 才会停止

## 结构

| 目录 | 内容 |
|---|---|
| `crates/ybfm-core` | 数据类型和通信协议 |
| `crates/ybfm-source` | Bilibili、YouTube 搜索和取音频地址 |
| `crates/ybfm-player` | 控制 mpv，取实时频谱 |
| `crates/ybfm-daemon` | 播放规则、收藏、定时 |
| `crates/ybfm-ipc` | 前端和后台的本机连接 |
| `crates/ybfm-gui` | CPUI 界面 |
| `crates/ybfm` | 命令行和后台进程 |

目前支持 Linux。`ybfm-prototype.html` 是界面定稿原型。

测试：`cargo test --workspace`，需要 mpv。
