# dy-live

[![CI](https://github.com/nuzutetsu007/dy-live-tui/actions/workflows/ci.yml/badge.svg)](https://github.com/nuzutetsu007/dy-live-tui/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/nuzutetsu007/dy-live-tui?display_name=tag)](https://github.com/nuzutetsu007/dy-live-tui/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

抖音直播客户端：**GPUI Kit 桌面端 + 内嵌 libmpv + 实时弹幕**；同时保留终端 TUI。
解析/签名/测速/找直播全部是纯 Rust，不调用 Python / curl / 浏览器。

![桌面端播放页](docs/screenshot-player.webp)

## 桌面端 `dy-live-gui`

- **完整链路**：房间号或链接 → 8 档清晰度 → 连通/延迟 → 播放；找直播、历史、重试都保留。
- **内嵌播放**：`rsmpv`（libmpv）软件渲染到 GPUI `RenderImage`，不弹外部窗口；`hwdec=auto-safe`。
- **弹幕**：抖音 WebSocket 实时弹幕；轨道/追尾/排队/去重，canvas 自绘深色描边，暂停冻结。
- **弹幕设置**：字号、透明度、显示区域、滚动时长、低配模式。
- **回退**：`DY_LIVE_MPV_MODE=external` 或 libmpv 初始化失败时自动调用系统 mpv。
- **暗色优先**：默认暗色，标题栏可切浅色。

### 构建

系统依赖（Debian / Ubuntu）：

```bash
sudo apt install build-essential pkg-config clang \
  libssl-dev libzstd-dev libfontconfig-dev libfreetype-dev \
  libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev libx11-xcb-dev \
  libasound2-dev libmpv-dev libvulkan-dev
```

Rust ≥ 1.92：

```bash
cargo build --release -p dy-live-gui
./target/release/dy-live-gui
```

### 按键

GUI 和 TUI 的键位一致，vim 风格：

| 页面 | 按键 | 作用 |
| --- | --- | --- |
| 输入 | `Enter` | 解析输入框里的房间号 / 链接 |
| 输入 | `Tab` | 打开「找直播」 |
| 输入 | `↑` `↓` | 进入历史导航（第一次只进入，不跳过当前高亮） |
| 输入 | `Esc` | 退出程序 |
| 历史导航 | `j` `k` / `↑` `↓` | 上下移动 |
| 历史导航 | `g` `G` | 跳到首 / 尾 |
| 历史导航 | `x` / `Space` | 标记 / 取消标记当前条目 |
| 历史导航 | `V` | 全选 / 取消全选 |
| 历史导航 | `d` / `Del` | 删除标记条目；没有标记时删当前行 |
| 历史导航 | `Enter` | 打开选中房间 |
| 历史导航 | `Esc` | 取消标记并返回输入框 |
| 找直播 | `←` `→` / `h` `l` | 切一级分区 |
| 找直播 | `[` `]` | 切游戏子分区 |
| 找直播 | `↑` `↓` / `j` `k` | 选择房间 |
| 找直播 | `g` `G` | 跳到列表首 / 尾 |
| 找直播 | `s` / `r` / `R` | 排序 / 下一批 / 刷新 |
| 找直播 | `Enter` / `Esc` | 打开选中房间 / 返回首页 |
| 清晰度 | `↑` `↓` / `j` `k` | 选择档位（首尾相接） |
| 清晰度 | `g` `G` | 跳到首 / 尾 |
| 清晰度 | `Enter` / `f` | 播放 / 强制播放（探测失败的也播） |
| 清晰度 | `p` / `r` | 重新测速 / 重新解析 |
| 清晰度 | `Esc` | 返回首页 |
| 播放 | `Space` / `K` / `Enter` | 暂停 / 继续 |
| 播放 | `J` `L` / `←` `→` | 后退 / 前进 10s、5s |
| 播放 | `↑` `↓` | 音量 +5 / -5 |
| 播放 | `M` / `C` | 静音 / 开关弹幕 |
| 播放 | `D` / `F` / `R` | 画质与弹幕设置 / 全屏 / 重连 |
| 播放 | 单击 / 双击画面 | 暂停 / 继续、全屏 |
| 播放 | `Esc` | 退出全屏，或回清晰度页 |

### 测试

```bash
# 一条命令：无头 +（有桌面时）真实窗口冒烟
scripts/gui-smoke.sh
scripts/gui-smoke.sh --headless   # CI / 无桌面：只跑无头部分

# 状态机 / 用户模拟（48 个用例）
cargo test -p dy-live-gui --test user_sim

# 弹幕轨道逻辑（11 个用例）
cargo test -p danmaku-engine

# 无头播放链路：libmpv → 软件渲染 → 校验 640x360 帧（CI 里也跑）
cargo test -p dy-live-gui --test playback_probe

# 真实窗口冒烟：自动启动 GUI、发按键、截图做像素断言
# 需要 Wayland + niri + grim + wtype；无桌面时自动跳过
cargo test -p dy-live-gui --test gui_smoke -- --test-threads=1

# release 性能采样：本地 1080x1920@60 视频，打印 CPU / 内存
cargo build --release -p dy-live-gui
scripts/perf-gui.sh
```

本地裸 `cargo test` / `cargo clippy` 不会构建 `crates/gui`（workspace 的
`default-members` 不含 GPUI），不会弹出真实窗口；要手动覆盖用 `--workspace` 或
`-p dy-live-gui`。

手动跑播放管线：

```bash
ffmpeg -hide_banner -loglevel error -y \
  -f lavfi -i testsrc=size=640x360:rate=30 -t 3 \
  -pix_fmt yuv420p -c:v libx264 /tmp/probe.mp4
./target/debug/dy-live-gui --probe /tmp/probe.mp4 /tmp/probe.ppm
```

## TUI（保留）

```
┌ dy-live TUI ────────────────────────────────────────────────┐
│ ▶ 主播杨树 · 全新3D僵尸毁灭工程   (在线 3000+)               │
├─────────────────────────────────────────────────────────────┤
│ 质量        分辨率        协议  连通    延迟     直链        │
│ 原画        1920x1080@60  FLV   ✓ 200   325 ms   _or4.flv    │
│ 原画        1920x1080@60  HLS   ✓ 200   295 ms   _or4.m3u8   │
│ 蓝光        1920x1080@45  HLS   ✓ 200   338 ms   _uhd.m3u8   │
│ 超清        1280x720@30   FLV   ✓ 200   312 ms   _hd.flv     │
│ 标清        960x540@25    HLS   ✓ 200  1377 ms   _ld.m3u8    │
├─────────────────────────────────────────────────────────────┤
│ ↑/↓ 选择  Enter 播放  f 强制播放  p 重测  r 重解析  q 退出   │
└─────────────────────────────────────────────────────────────┘
```

### 依赖

- Rust ≥ 1.92（工作区统一；桌面端依赖 GPUI Kit）
- TUI 播放需要 `mpv` 在 `PATH` 里（不装也能用 `--resolve` / `--dry-run`）

### 构建 & 安装

直接下预编译包（推荐）：

```bash
# Linux x86_64（包含 dy-live-gui + dy-live-tui）
curl -L https://github.com/nuzutetsu007/dy-live-tui/releases/latest/download/dy-live-x86_64-unknown-linux-gnu.tar.gz \
  | tar xz
install -m755 dy-live-gui dy-live-tui ~/.local/bin/

# 其它平台把文件名换成：
#   dy-live-aarch64-unknown-linux-gnu.tar.gz   （GUI + TUI）
#   dy-live-aarch64-apple-darwin.tar.gz        （仅 TUI）
```

每个包旁边都有对应的 `.sha256`，`SHA256SUMS.txt` 里是全部。

从源码：

```bash
git clone https://github.com/nuzutetsu007/dy-live-tui
cd dy-live-tui
cargo build --release -p dy-live-gui -p dy-live-tui
ln -sf "$PWD/target/release/dy-live-gui" ~/.local/bin/dy-live-gui
ln -sf "$PWD/target/release/dy-live-tui" ~/.local/bin/dy-live-tui
```

### 用法

```bash
dy-live-tui                          # 打开输入页
dy-live-tui 456497901213             # 带初始房间号，直接开始解析
dy-live-tui https://live.douyin.com/456497901213   # 直接粘链接也行
dy-live-tui --dry-run 456497901213   # 只解析+探测，不启动 mpv
dy-live-tui --resolve 456497901213   # 非交互：打印房间信息 + 全部直链
dy-live-tui --danmaku-probe 456497901213   # 只连弹幕，把聊天/礼物/在线人数打到终端
dy-live-tui --no-danmaku 456497901213      # 播放时不显示弹幕叠加层
```

不带参数启动时会自动填入上次观看的房间号，按一次 `Enter` 即可重看；
输入页按 `Tab` 进入「找直播」。

`--dry-run` 选中后不播放，把直链写入 `~/.cache/dy-live-tui/last-url`，可以自己喂给别的播放器：

```bash
mpv "$(cat ~/.cache/dy-live-tui/last-url)"
```

### 按键

| 页面 | 按键 | 作用 |
| --- | --- | --- |
| 输入 | `Enter` | 解析 |
| 输入 | `Tab` | 进入「找直播」分区页 |
| 输入 | `↑` `↓` | 进入历史导航；第一次按键只进入，不跳过当前高亮 |
| 历史导航 | `j` `k` / `↑` `↓` | 上下移动（到头不回绕） |
| 历史导航 | `g` `G` | 跳到首 / 尾 |
| 历史导航 | `x` / `Space` | 标记 / 取消标记当前条目 |
| 历史导航 | `V` | 全选 / 取消全选 |
| 历史导航 | `d` / `Del` | 删除标记条目；没有标记时删当前行 |
| 历史导航 | `Enter` | 打开选中房间 |
| 历史导航 | `Esc` | 取消标记并返回输入模式 |
| 输入 | `Ctrl-U` | 清空输入 |
| 输入 | `Esc` | 退出 |
| 找直播 | `←` `→` / `h` `l` | 切一级分区（聊天/音乐/游戏/…，共 8 个） |
| 找直播 | `[` `]` | 切游戏子分区（综合 / 三角洲 / 王者 / 无畏契约…） |
| 找直播 | `↑` `↓` / `j` `k` | 选择房间 |
| 找直播 | `g` `G` | 跳到列表首 / 尾 |
| 找直播 | `s` | 切换在线人数升序 / 降序（升序把小的排前面） |
| 找直播 | `r` | 拉下一批（真分页，最多 200 个） |
| 找直播 | `R` | 清空已看记录，从第 1 页重来 |
| 找直播 | `Enter` | 打开该房间（直接进解析/直链页） |
| 找直播 | `Esc` | 返回输入页 |
| 加载 | `Esc` / `q` | 取消解析 |
| 列表 | `↑` `↓` / `j` `k` | 选择候选 |
| 列表 | `g` `G` | 跳到首 / 尾 |
| 列表 | `Enter` | 用 mpv 播放 |
| 列表 | `f` | 强制播放（探测失败的也播） |
| 列表 | `p` | 重新探测所有直链 |
| 列表 | `r` | 重新解析房间（拿新 sign） |
| 列表 | `Esc` | 返回输入页（`--dry-run` 下直接退出） |
| 列表 | `q` | 退出 |

支持括号粘贴（bracketed paste），链接里带 `?enter_from=...` 也能识别。

### 找直播

输入页按 `Tab` 进分区页，按抖音直播的 8 个一级分区列出**正在直播**的房间
（纯文本：主播 / 标题 / 在线人数，没有封面和头像）。`Esc` 回输入页。

| 分区 | 聊天 | 音乐 | 游戏 | 二次元 | 舞蹈 | 文化 | 生活 | 运动 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| key | `4_101` | `4_102` | `4_103` | `4_104` | `4_105` | `4_106` | `4_107` | `4_108` |
| partition | `101` | `102` | `103` | `104` | `105` | `106` | `107` | `108` |

- 数据来自 `https://live.douyin.com/webcast/web/partition/detail/room/v2/`，
  用纯 Rust 移植的 `a_bogus` 签名（`src/abogus.rs`，无 Node/Python/浏览器依赖），
  支持真正的 `offset` 分页；每个分区最多 **200 个**房间。
  签名失败时自动退回 `https://live.douyin.com/categorynew/<key>` 的 SSR 热榜
  （只有 15 个热门房间，界面标题会标「热榜回退」，此时不能翻页，按 `R` 重试）。
- 每页 15 个，按需加载，不预取 200 个：`r` 追加下一页并自动按房间号去重，
  `R` 清空本分区已看记录、从第 1 页重来。`←`/`→`（或 `h`/`l`）切分区，
  `↑`/`↓`（或 `j`/`k`）选房间，`g`/`G` 跳首尾。
- **游戏**分区多一行子分区栏：综合 + 三角洲行动 / 王者荣耀 / 无畏契约 /
  英雄联盟 / 和平精英 / QQ飞车端游 / 穿越火线 / 绝地求生 / 火影忍者手游，
  用 `[` / `]` 切换。子分区人少，更容易刷到小主播。
- `s` 在人数升序 / 降序之间切换：默认降序（大主播在前），切到升序就能从
  几十人在线的小房间看起。
- 每页结果缓存 5 分钟，存在 `~/.cache/dy-live-tui/discover-<key>-<offset>.json`
  （`:` 会替换成 `_`）；`R` 绕过缓存。
- 已看记录只存在内存里，按分区记房间号，不落盘，重启即忘。
- 切换分区太快时，过期分区的响应会被丢弃，不会覆盖当前列表。
- 选中按 `Enter` 直接复用单房间解析链路：房间号 → 带签名直链 → 探测 → mpv。

### 历史记录

只记录**用 mpv 成功打开过**（退出码 0）的直播间，保存在
`~/.cache/dy-live-tui/history.tsv`，最近 12 条，同房间自动去重并挪到最前。

```
最近打开 3 条  ↑/↓ 进入历史导航
❯[ ] 主播杨树  456497901213  全新3D僵尸毁灭工程
 [x] 某人      123456789     标题B
```

每行依次是 **勾选框 `[ ]`/`[x]` / 主播名 / 房间号 / 标题**，同名主播也能靠房间号区分。
列表按窗口高度显示（最多 12 条），选中项尽量居中滚动，条目多了也不会跑出屏幕。

按 `↑`/`↓` 进入 vim 风格的历史导航（**第一次按键只进入，不跳过当前高亮**）：

- `j`/`k`（或 `↑`/`↓`）移动，`g`/`G` 跳首尾；vim 逻辑，到头不回绕。
- `x` 或 `Space` 标记 / 取消标记当前条目，`V`（`Ctrl-A` 同效）全选 / 取消全选。
- `d` 或 `Del` 删除：有标记时删所有标记项，没标记时删当前行；删除立即写回 `history.tsv`。
- `Enter` 直接打开选中房间，`Esc` 取消标记并回到输入模式。

被删掉的条目如果正显示在输入框里，输入框会自动跟到同一位置的邻行。

启动时如果没带参数，会把上次看的房间号直接填进输入框——**按一次回车就能重看**。
输入模式下普通字母 / 数字仍然照常输入 URL，只有进入历史导航后 `j`/`k`/`x` 等才当 vim 命令。
`--dry-run` 不会写入历史，解析失败/下播/播放失败也不会。

清空历史：`rm ~/.cache/dy-live-tui/history.tsv`。

### 弹幕

播放时默认在视频上挂一个弹幕叠加层（`--no-danmaku` 关闭）：

- 左下角是最新 8 条聊天 / 礼物，昵称按人上色，向上滚动；
- 左上角是并发在线人数；
- 只处理聊天、礼物、在线人数，成员进出 / 点赞等高频消息忽略（和 PureLive 一致）。

实现是纯 Rust 的抖音 web IM WebSocket：

1. 用 `data.data[0].id_str`（本场的内部 room_id，不是网页房间号）算 `signature`
   （`xBogus(md5(固定 13 个参数的 stub))`），连
   `wss://webcast100-ws-web-{lq,hl}.douyin.com/webcast/im/push/v2/`。
2. 连上立刻发 `hb`，之后每 10 秒一次；45 秒收不到任何帧就重连；
   需要 ack 的帧先回 `PushFrame{logType:"ack", payload:internalExt}`。
3. 帧是 protobuf，`payloadEncoding=gzip`（或负载以 `1f 8b` 开头）时先解压。
4. 通过 mpv 的 `--input-ipc-server` 发 `osd-overlay`（ASS 格式）画字；
   连接断开 overlay 会消失，所以 IPC 连接一直开到 mpv 退出。

只想看弹幕、不开播放器时用 `--danmaku-probe`：

```bash
dy-live-tui --danmaku-probe 456497901213 --danmaku-seconds 30
```

```
房间: 主播杨树 · 抖音第一文明GTA6
room_id=7710939914103540523  user_unique_id=7477938403527409968  运行 30 秒

[  0.0s] 连接 webcast100-ws-web-lq.douyin.com（第 1 次）
[  0.6s] 已连接
[  0.8s] 輕悄悄 靜飄飄/mg: 这雕像有点东西
[  0.9s] 在线 5918
```

弹幕协议部分（签名、protobuf、帧解码、重连时序）移植自
[PureLive](https://github.com/wzgrx/PureLive)（AGPL-3.0），详见 `NOTICE.md`。

看不到弹幕时依次检查：

1. 跑的是不是新编译的二进制——`dy-live-tui --help` 里应该有 `--danmaku-probe`；
   用 `cargo build --release` 后，指向 `target/release` 的软链才会更新。
2. `DY_LIVE_DEBUG=1 dy-live-tui ...`，播放时 stderr 会打印
   `[danmaku] overlay N 字节`，同时把最近一帧 ASS 写到 `/tmp/dy-live-overlay.ass`；
   有输出就说明弹幕在发，只是画面里没看见（检查 mpv 版本 / 是否被 `--osd-level=0` 关掉）。
3. 房间已经下播或没有 `id_str` 时不会挂弹幕，用 `--danmaku-probe <房间号>` 单独确认。

### 原理

1. `GET https://live.douyin.com/<rid>`，顺手拿 `ttwid` cookie（可选，拿不到也继续）。
2. `GET https://live.douyin.com/webcast/room/web/enter/?...&web_rid=<rid>`
   → `data.data[0].stream_url` 里的 `hls_pull_url_map` / `flv_pull_url`，**只有这里返回的地址带 `sign`**。
   页面 HTML 内嵌的地址没有签名，直接拉会被 CDN 403，所以不能从页面正则抠地址。
3. 优先读 `stream_url.live_core_sdk_data.pull_data` 里的完整档位表：
   `options.qualities` 给出 sdk_key / 中文名 / 分辨率 / 帧率 / level，
   `stream_data`（一个 JSON 字符串）给出各档的 `hls` / `flv` 地址。
   这里比老的 `hls_pull_url_map` 多出 **原画（`origin` / `_or4`，1080p 60fps）**，
   实测约 15 Mbps；老房间没有这份数据时退回 `hls_pull_url_map`（`FULL_HD1` 即蓝光 45fps）。
4. 按 `level` 从高到低排序（原画 → 蓝光 → 超清 → 高清 → 标清），同一档位 **FLV 优先、HLS 兜底**，按 URL 去重。
5. 每条直链发 `Range: bytes=0-2047` 请求探测（只看状态码，不下载内容），4 路并发；
   GUI 把每条直链拆成独立异步任务，谁先回来谁先显示，不等整批超时的慢线路。
6. 选中后暂停 TUI（退出 alternate screen）→ `mpv --ytdl=no --force-media-title=... --input-ipc-server=... <url>`
   → 弹幕线程连同一个 socket 画 overlay → mpv 退出后恢复 TUI，退出码为 0 才记入历史。

签名 URL 形如：

```
http://pull-hls-e13.douyincdn.com/third/stream-<stream_id>_uhd.m3u8
    ?expire=<unix_ts>&sign=<32位 md5>&arch_hrchy=h1
```

`expire` 一般 12 小时左右；主播重开播会换 stream key，旧链接失效——所以播放前尽量一次选好，过期就按 `r` 重新解析。

### 开发

项目按测试驱动开发（TDD）：先写会失败的测试，再实现，最后跑 `cargo fmt`、
`cargo clippy --release -- -D warnings`、`cargo test`。
单测完全离线；需要网络的集成测试用 `cargo test -- --ignored`（见下方「测试」），
当前为 **88 passed / 3 ignored**。

### 测试

```bash
cargo test                  # 离线单测：房间号解析、探测状态判定、发现页解析/缓存、历史增删、TestBackend 渲染、弹幕签名/解码
cargo test -- --ignored     # 真实网络集成测试（discover 与 douyin 的联网测试，房间需正在直播）
```

非 TTY 环境下冒烟测试（不会弹窗）：

```bash
cargo build
{ printf '456497901213\r'; sleep 12; printf '\r'; sleep 2; printf 'q'; } \
  | script -qec 'stty rows 24 cols 100; ./target/debug/dy-live-tui --dry-run' /dev/null
cat ~/.cache/dy-live-tui/last-url
```

### 已知限制

- **编码只有 H.264**：`stream_url.extra` 里 `h265_enable` / `bytevc1_enable` 都是 false，
  `options.qualities[].v_codec` 全是 `264`；换 `support_h265=1` / `v_codec=265` 也不会变。
  是否给 H.265 取决于主播推流和平台转码，web 接口这一路基本只发 H.264；AV1 直播拉流目前没有。
- 只支持普通直播间；VR、连麦、付费等模式 web 端接口可能不给 `stream_url`。
- 风控（`status=0` 且无数据）时只能重试，或挂上浏览器里的 cookie。
- 播放交给系统 mpv，若 `~/.config/mpv/mpv.conf` 里有 `fs=yes` 会全屏；mpv 载入失败时不会开窗，看它的 stderr 即可。
- 不做录制，只做「解析 + 交给播放器」。