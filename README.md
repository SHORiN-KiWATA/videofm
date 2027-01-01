<img src="assets/icons/128.png" width="96" alt="">

# 听视频不啦（videofm）

Bilibili 和 YouTube 音频播放器。可以按关键词随机播放音乐，也可以搜索后挑选小说、解说等视频只听声音。

## 安装

Arch Linux：

```sh
paru -S videofm-bin
```

从源码安装到当前用户的目录，需要 Rust、C++ 编译器和 ALSA：

```sh
./install.sh
```

可选依赖：`yt-dlp`（YouTube）、`mpv`（看视频）、`ffmpeg`（下载视频）。

## 使用

- 打开界面：`videofm gui`；命令行用法：`videofm help`；给 AI Agent 的说明：`videofm guide`
- 登录 Bilibili（可选）：在引导页或设置中扫码，或执行 `videofm login`
- 关掉窗口后继续在托盘里运行：左键打开窗口，中键播放或暂停，右键菜单里可以退出。`videofm quit` 也能退出
- 播放进度和播放列表会保存，下次打开时从原处继续

## 结构

| 目录 | 内容 |
|---|---|
| `crates/videofm-core` | 数据类型和通信协议 |
| `crates/videofm-source` | Bilibili、YouTube 搜索和取音频地址 |
| `crates/videofm-player` | 下载、解码、声音输出和实时频谱 |
| `crates/videofm-video` | 用 mpv 看视频，把弹幕排成字幕 |
| `crates/videofm-daemon` | 播放规则、收藏、历史、登录、定时 |
| `crates/videofm-ipc` | 前端和后台的本机连接 |
| `crates/videofm-gui` | CPUI 界面 |
| `crates/videofm` | 命令行和后台进程 |

目前支持 Linux。`ybfm-prototype.html` 是界面定稿原型。

测试：`cargo test --workspace`。

打发布包：`scripts/package.sh`。

## 说明

本项目与 Bilibili、YouTube 无关，使用时请遵守两个网站的服务条款。登录信息只保存在本机。

## 许可证

[MIT](LICENSE)。编译好的程序还包含其他开源库，包括 MPL-2.0 的 Symphonia 和采用 FDK-AAC 许可证的 AAC 解码器，许可证全文见发布包里的 `THIRD-PARTY-LICENSES.txt`。
