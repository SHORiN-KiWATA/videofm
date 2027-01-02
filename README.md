<div align="center">

<img src="assets/icons/256.png" width="128" alt="logo">

# 听视频不啦

videofm

<img src="assets/preview.png" width="720" alt="主界面和搜索结果">

</div>

使用 [CPUI](https://github.com/DEEIX-AI/cpui) 编写的简洁美观的软件，秒开极速。以类似 FM 的形式收听 Bilibili、YouTube 等视频平台的音乐视频，也可以用来听解说、听实况。

如果安装了 mpv，还支持用 mpv 播放视频，Bilibili 视频和直播支持弹幕显示。

支持 MPRIS，可以用媒体键和桌面上的媒体控件操作。

## 安装

目前支持 x86_64 Linux。

Arch Linux：

```sh
paru -S videofm-bin
```

其他发行版可以从 [Releases](https://github.com/SHORiN-KiWATA/videofm/releases/latest) 下载，需要 glibc 2.43 或更新版本，低于这个版本请从源码编译。

AUR 包会一并装上下面三个程序，其他方式安装时按需自行安装：

- `yt-dlp`：搜索和播放 YouTube
- `mpv`：看视频
- `ffmpeg`：下载视频

安装后从应用菜单打开“听视频不啦”，或执行 `videofm gui`。命令行用法见 `videofm help`。

## 从源码编译

需要 Rust、C++ 编译器、pkg-config 和 ALSA 开发文件。

```sh
git clone https://github.com/SHORiN-KiWATA/videofm.git
cd videofm
./install.sh
```

会安装到 `~/.local`，请确认 `~/.local/bin` 在 `PATH` 里。

## 赞助

我用业余时间自费开发了这个项目，如果觉得不错的话可以到[赞助页](https://github.com/SHORiN-KiWATA/.github/blob/main/SPONSOR.md)赞助一手，你的支持会让它持续更新下去。

## 许可证

[MIT](LICENSE)。发布包里包含的第三方库使用各自的许可证，见包内的 `THIRD-PARTY-LICENSES.txt`。
