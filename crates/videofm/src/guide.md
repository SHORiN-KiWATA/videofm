# 听视频不啦（videofm）使用说明（给 AI Agent）

videofm 按关键词从 Bilibili 和 YouTube 播放音频：可以按关键词随机播放（随机 FM，越靠前的结果越先播放），也可以搜索后指定播放小说、解说等任意视频的声音。结果不够准时，多加几个关键词，例如 `videofm fm 陈奕迅 十年 现场`。第一次执行命令时后台自动启动，命令结束后继续播放。后台退出后会保留进度和播放列表，`videofm play` 可以接着播放。

## 常用

    videofm fm 周杰伦        按关键词开始随机 FM，省略关键词则播放推荐
    videofm search 三体 有声书            列出搜索结果，行首是编号
    videofm search 三体 有声书 --play 3   从第 3 个结果开始按顺序播放；有多集的视频会逐集播放
    videofm search 三体 --queue 2,5       把第 2、5 个结果加入播放列表，当前视频放完后依次播放
    videofm search 三体 --sort views      按播放量排序，newest 按最新，recommended 为网站推荐顺序；播放或排队时要带上同样的 --sort，编号才对得上
    videofm search 周杰伦 --live           列出正在直播的直播间（也可以写房间号或直播间链接），同样可以加 --play、--queue、--sort
    videofm queue            查看播放列表；queue play 2 立即播放，queue remove 2 移出，queue clear 清空
    videofm queue show 2     第 2 项是合集时列出里面的视频；queue play 2 5 从合集的第 5 个开始播放
    videofm queue fav 2      收藏播放列表的第 2 项，queue dislike 2 标记为不感兴趣；是合集时对整个合集生效
    videofm status           查看播放状态
    videofm next             下一首（prev 上一首）
    videofm pause            暂停（play 继续，toggle 切换）
    videofm volume 40        音量 0 到 100，也可以写 +10、-10
    videofm mute             静音或取消静音
    videofm seek 90          跳到第 90 秒，也可以写 1:30、+15、-15
    videofm timer 30         30 分钟后暂停，0 为取消
    videofm info             当前视频的发布时间、播放量、音质、链接和简介
    videofm video            用 mpv 看当前视频，Bilibili 有弹幕；看时暂停音频，关闭窗口或 video close 后接着听
    videofm download         下载当前视频（MP4，最高 1080p）到下载目录，也可以写保存路径
    videofm dislike          不感兴趣：换下一首，以后搜到也不再播放
    videofm disliked         不感兴趣列表；disliked remove 2 取消第 2 个
    videofm played           播放历史，最近的在最前；played play 3 播放第 3 首，played remove 3 删除第 3 条，played clear 清空
    videofm history          查看搜索过的关键词，history clear 清空
    videofm gui              打开界面（会一直占用终端，直到关窗）
    videofm quit             停止播放，退出后台并关闭窗口

## 合集

Bilibili 视频属于某个合集时，加入播放列表的是整个合集，只占一项，从加入的那个视频开始按顺序播放到末尾，放完才移出（正在放的合集也算在待播放的项数里）。同一个合集再加入别的视频不会多出一项。`next` 换到合集里的下一个视频；要跳过整个合集，用 `queue remove` 移出后再 `next`。用 `search --play` 直接播放合集里的视频时，整个合集也会加入播放列表，从这个视频接着往后播放，放完再继续后面的搜索结果；没放完就改放别的搜索结果、FM 或收藏时，它会自动移出。收藏播放列表里的合集，收藏的也是整个合集，`favs show 3` 列出里面的视频。

## 直播

直播没有进度和时长，不能 `seek`、`download`；暂停后再播放，收听的是最新内容。状态里的 `position` 是已听的秒数。`videofm video` 可以用 mpv 看直播，暂时没有弹幕。随机 FM 不会播放直播。主播下播后，播放列表里还有内容就接着播放，没有就停下。

## 收藏

    videofm fav              收藏当前歌曲，再执行一次取消收藏；按搜索关键词自动分组
    videofm favs             列出收藏，行首是编号
    videofm favs play        播放全部收藏
    videofm favs play 3      从第 3 首开始播放
    videofm favs play -g 分组名
    videofm favs remove 3 5  按编号取消收藏
    videofm favs rename 旧分组名 新分组名

编号会随收藏的增减变化，操作前请重新执行 `videofm favs`。播放收藏时会退出随机 FM；再执行 `videofm fm` 回到随机。

## 设置

    videofm set                       列出全部设置
    videofm set source bilibili,live  音源：bilibili、youtube、live（Bilibili 直播），多个用逗号分隔
    videofm set end pause             单曲播完后：loop 继续播放，pause 暂停
    videofm set favs sequential       收藏播放：loop 循环，sequential 顺序
    videofm set queue shuffle         播放列表：sequential 按顺序（默认），shuffle 随机
    videofm set results off           界面搜索时显示结果：on 显示，off 直接随机播放
    videofm set sort views            默认排序方式：recommended 推荐，views 播放量，newest 最新
    videofm set music off             Bilibili 搜索范围：on 仅音乐分区（默认），off 全站。找小说、解说等内容前先关掉
    videofm set watch off             看视频功能：on 或 off
    videofm set danmaku off           看视频时的弹幕：on 或 off

## 登录

    videofm login            在终端显示二维码，用 Bilibili 手机客户端扫码登录（需要用户本人操作）
    videofm logout           退出 Bilibili 登录
    videofm login youtube firefox   使用 Firefox 里已有的 YouTube 登录（logout youtube 退出）

登录是可选的，登录后 Bilibili 的搜索和音质以该账号为准。登录信息只保存在本机的 `~/.local/share/videofm/bilibili.json`，等同于密码，不要读取或外传。YouTube 只记录浏览器名，登录信息由 yt-dlp 每次从浏览器读取，只用于搜索和限制观看的视频。

## 约定

- `fm`、`search --play`、`next`、`prev`、`play`、`favs play` 会等到开始播放才返回，最多 30 秒。加 `--no-wait` 立即返回。
- 默认输出已经很短，一般不用加 `--json`。加上后输出 JSON，时间单位是秒；操作类命令只返回与该操作有关的几项，完整状态用 `videofm status --json`。
- 列表最多输出 20 条，可用 `--limit 50` 调整；JSON 里的 `n` 就是编号。
- 退出码：0 成功，1 执行失败（原因在标准错误），2 命令有误。
- 关键词以 `-` 开头时写在 `--` 后面：`videofm fm -- -关键词`。
- 听 YouTube 需要安装 yt-dlp；看视频需要 mpv；下载视频需要 ffmpeg。
