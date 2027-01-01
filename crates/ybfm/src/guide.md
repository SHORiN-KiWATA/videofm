# ybfm 使用说明（给 AI Agent）

ybfm 按关键词从 Bilibili 和 YouTube 播放音频：可以按关键词随机播放（随机 FM，越靠前的结果越先播放），也可以搜索后指定播放小说、解说等任意视频的声音。结果不够准时，多加几个关键词，例如 `ybfm fm 陈奕迅 十年 现场`。第一次执行命令时后台自动启动，命令结束后继续播放。

## 常用

    ybfm fm 周杰伦        按关键词开始随机 FM，省略关键词则播放推荐
    ybfm search 三体 有声书            列出搜索结果，行首是编号
    ybfm search 三体 有声书 --play 3   从第 3 个结果开始按顺序播放；有多集的视频会逐集播放
    ybfm search 三体 --queue 2,5       把第 2、5 个结果加入播放列表，当前视频放完后依次播放
    ybfm search 三体 --sort views      按播放量排序，newest 按最新，recommended 为网站推荐顺序；播放或排队时要带上同样的 --sort，编号才对得上
    ybfm queue            查看播放列表；queue play 2 立即播放，queue remove 2 移出，queue clear 清空
    ybfm status           查看播放状态
    ybfm next             下一首（prev 上一首）
    ybfm pause            暂停（play 继续，toggle 切换）
    ybfm volume 40        音量 0 到 100，也可以写 +10、-10
    ybfm mute             静音或取消静音
    ybfm seek 90          跳到第 90 秒，也可以写 1:30、+15、-15
    ybfm timer 30         30 分钟后暂停，0 为取消
    ybfm info             当前视频的播放量、音质、链接和简介
    ybfm video            用 mpv 看当前视频，Bilibili 有弹幕；看时暂停音频，关闭窗口或 video close 后接着听
    ybfm download         下载当前视频（MP4，最高 1080p）到下载目录，也可以写保存路径
    ybfm dislike          不感兴趣：换下一首，以后搜到也不再播放
    ybfm disliked         不感兴趣列表；disliked remove 2 取消第 2 个
    ybfm played           播放历史，最近的在最前；played play 3 播放第 3 首，played clear 清空
    ybfm history          查看搜索过的关键词，history clear 清空
    ybfm gui              打开界面（会一直占用终端，直到关窗）
    ybfm quit             停止播放并退出后台

## 收藏

    ybfm fav              收藏当前歌曲，再执行一次取消收藏；按搜索关键词自动分组
    ybfm favs             列出收藏，行首是编号
    ybfm favs play        播放全部收藏
    ybfm favs play 3      从第 3 首开始播放
    ybfm favs play -g 分组名
    ybfm favs remove 3 5  按编号取消收藏
    ybfm favs rename 旧分组名 新分组名

编号会随收藏的增减变化，操作前请重新执行 `ybfm favs`。播放收藏时会退出随机 FM；再执行 `ybfm fm` 回到随机。

## 设置

    ybfm set                       列出全部设置
    ybfm set source bilibili       音源：bilibili、youtube 或 both
    ybfm set end pause             单曲播完后：loop 继续播放，pause 暂停
    ybfm set favs sequential       收藏播放：loop 循环，sequential 顺序
    ybfm set results off           界面搜索时显示结果：on 显示，off 直接随机播放
    ybfm set sort views            默认排序方式：recommended 推荐，views 播放量，newest 最新
    ybfm set music off             Bilibili 搜索范围：on 仅音乐分区（默认），off 全站。找小说、解说等内容前先关掉
    ybfm set watch off             看视频功能：on 或 off
    ybfm set danmaku off           看视频时的弹幕：on 或 off

## 登录

    ybfm login            在终端显示二维码，用 Bilibili 手机客户端扫码登录（需要用户本人操作）
    ybfm logout           退出 Bilibili 登录
    ybfm login youtube firefox   使用 Firefox 里已有的 YouTube 登录（logout youtube 退出）

登录是可选的，登录后 Bilibili 的搜索和音质以该账号为准。登录信息只保存在本机的 `~/.local/share/ybfm/bilibili.json`，等同于密码，不要读取或外传。YouTube 只记录浏览器名，登录信息由 yt-dlp 每次从浏览器读取，只用于搜索和限制观看的视频。

## 约定

- `fm`、`search --play`、`next`、`prev`、`play`、`favs play` 会等到开始播放才返回，最多 30 秒。加 `--no-wait` 立即返回。
- 默认输出已经很短，一般不用加 `--json`。加上后输出 JSON，时间单位是秒；操作类命令只返回与该操作有关的几项，完整状态用 `ybfm status --json`。
- 列表最多输出 20 条，可用 `--limit 50` 调整；JSON 里的 `n` 就是编号。
- 退出码：0 成功，1 执行失败（原因在标准错误），2 命令有误。
- 关键词以 `-` 开头时写在 `--` 后面：`ybfm fm -- -关键词`。
- 听 YouTube 需要安装 yt-dlp；看视频需要 mpv；下载视频需要 ffmpeg。
