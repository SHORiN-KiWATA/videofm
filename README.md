# YBFM

Bilibili 和 YouTube 音频播放器。可以按关键词随机播放音乐，也可以搜索后挑选小说、解说等视频只听声音。

- 安装：`./install.sh`，需要 Rust、C++ 编译器和 ALSA；可选：yt-dlp（听 YouTube）、mpv（看视频）、ffmpeg（下载视频）
- 打开界面：`ybfm gui`；命令行用法：`ybfm help`；给 AI Agent 的说明：`ybfm guide`
- 登录 Bilibili（可选）：在引导页或设置中扫码，或执行 `ybfm login`
- 关掉窗口后继续播放，`ybfm quit` 才会停止

## 结构

| 目录 | 内容 |
|---|---|
| `crates/ybfm-core` | 数据类型和通信协议 |
| `crates/ybfm-source` | Bilibili、YouTube 搜索和取音频地址 |
| `crates/ybfm-player` | 下载、解码、声音输出和实时频谱 |
| `crates/ybfm-video` | 用 mpv 看视频，把弹幕排成字幕 |
| `crates/ybfm-daemon` | 播放规则、收藏、历史、登录、定时 |
| `crates/ybfm-ipc` | 前端和后台的本机连接 |
| `crates/ybfm-gui` | CPUI 界面 |
| `crates/ybfm` | 命令行和后台进程 |

目前支持 Linux。`ybfm-prototype.html` 是界面定稿原型。

测试：`cargo test --workspace`。
