# ybfm 使用说明（给 AI Agent）

ybfm 按关键词从 Bilibili 和 YouTube 随机播放音乐。没有播放列表：指定一个关键词后，会从网站返回的结果里持续随机播放，越靠前的越先播放。结果不够准时，多加几个关键词，例如 `ybfm fm 陈奕迅 十年 现场`。第一次执行命令时后台自动启动，命令结束后继续播放。

## 常用

    ybfm fm 周杰伦        按关键词开始随机 FM，省略关键词则播放推荐
    ybfm status           查看播放状态
    ybfm next             下一首（prev 上一首）
    ybfm pause            暂停（play 继续，toggle 切换）
    ybfm volume 40        音量 0 到 100，也可以写 +10、-10
    ybfm mute             静音或取消静音
    ybfm seek 90          跳到第 90 秒，也可以写 1:30、+15、-15
    ybfm timer 30         30 分钟后暂停，0 为取消
    ybfm info             当前视频的音质、链接和简介
    ybfm dislike          不感兴趣：换下一首，以后搜到也不再播放
    ybfm played           播放历史，按播放先后排列；played play 3 播放第 3 首，played clear 清空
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

## 登录

    ybfm login            在终端显示二维码，用 Bilibili 手机客户端扫码登录（需要用户本人操作）
    ybfm logout           退出 Bilibili 登录
    ybfm login youtube firefox   使用 Firefox 里已有的 YouTube 登录（logout youtube 退出）

登录是可选的，登录后 Bilibili 的搜索和音质以该账号为准。登录信息只保存在本机的 `~/.local/share/ybfm/bilibili.json`，等同于密码，不要读取或外传。YouTube 只记录浏览器名，登录信息由 yt-dlp 每次从浏览器读取，只用于搜索和限制观看的视频。

## 约定

- `fm`、`next`、`prev`、`play`、`favs play` 会等到开始播放才返回，最多 30 秒。加 `--no-wait` 立即返回。
- 任何命令加 `--json` 输出 JSON，适合程序读取；时间单位是秒。
- 退出码：0 成功，1 执行失败（原因在标准错误），2 命令有误。
- 关键词以 `-` 开头时写在 `--` 后面：`ybfm fm -- -关键词`。
- 听 YouTube 需要安装 yt-dlp。
