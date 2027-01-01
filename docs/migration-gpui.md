# dy-live 迁移到 GPUI Kit + libmpv：计划与进度

> 这份文档是迁移的唯一事实来源。上下文被压缩后，先读这里，再动代码。
>
> 最后更新：2027-01-01
> 当前分支：`master`（GPUI Kit 1.2.0 路线已并入主线，v0.6.0 起）
> 当前阶段：**功能与性能已收口**（M0–M6 完成；仅剩历史多选等可选优化）

---

## 0. 目标与硬约束

把现有的 ratatui TUI 迁移成 GPUI Kit 桌面应用，视频用 libmpv 内嵌播放，弹幕由 GPUI 自己绘制叠在画面上。

**硬约束（不要擅自改）：**

1. **UI 必须是 GPUI Kit**，不是 WebView / Dioxus / 其他 web 框架。
2. **播放绑定用 `rsmpv`**，不用已弃用的 `libmpv2`，也不引 `mpv-engine` 这层额外封装。
3. **TUI 保留**：workspace 里同时存在 `dy-live-tui`（旧）和 GUI 二进制，TUI 必须始终能编、能跑。
4. **解析/弹幕协议层不重写**：`douyin` / `abogus` / `discover` / `history` / `danmaku` 原样复用，只搬位置。
5. **不抄 DTV 代码**：`chen-zeong/DTV` 没有 LICENSE，只参考算法与交互，按自己的实现重写。

---

## 1. 版本锁定

| 组件 | 版本 | 说明 |
| --- | --- | --- |
| `gpui-kit` | **`=1.2.0`**（2026-12-28） | 1.x 已承诺 semver，仍精确锁，升级单独验证 |
| 底层 GPUI | 官方 `gpui =0.3.0` | 由 gpui-kit 1.2.0 精确锁定，不要单独声明 |
| Rust | **>= 1.92** | 本机 1.95；`oo7 0.6.0` 要求 1.92 |
| `rsmpv` | **`0.2.1`** + `features = ["render"]` | clean-room 绑定；`rsmpv-sys` 默认 `pkg-config mpv` |
| libmpv | 系统 2.6.0 | 最低支持 client API 1.108（mpv 0.33） |
| 弹幕协议 | 项目内 `dy-live-core` | 来自 PureLive（AGPL-3.0），见 `NOTICE.md` |

Linux 依赖（本机已具备，缺 `zstd` 的 pkg-config，暂不需要）：
`gcc g++ clang libfontconfig-dev libwayland-dev libxkbcommon-x11-dev libx11-xcb-dev libssl-dev libasound2-dev libvulkan1`
（`libwebkit2gtk-4.1-dev` 只有用 webview 才需要，不要引。）

---

## 2. 目录规划

```
Cargo.toml                     # [workspace] + [workspace.package] + [workspace.dependencies]
crates/
  core/                        # dy-live-core：无 UI
    src/{lib,douyin,abogus,discover,history}.rs
    src/danmaku/{mod,pb,protocol,sign,ws}.rs
    tests/fixtures/douyin/     # 从根 tests/ 搬来（include_str! 路径保持 ../../tests/fixtures）
  tui/                         # dy-live-tui：现有 ratatui 前端，原样保留
    src/{main,app,ui,mpv}.rs
  gui/                         # dy-live-gui：新增，GPUI Kit（M2 开始）
  danmaku-engine/              # 纯逻辑弹幕引擎（M4 开始）
refs/                          # 本地参考文档，已 gitignore，不入库
  gpui-kit/1.2.0/{html,llms.txt,llms-full.txt,urls.txt}
  dtv/                         # 弹幕引擎源码参考（无 LICENSE，只读）
  flick/{playback.rs,video_frame_ui.rs}
  rsmpv/0.2.1/{README.md,docs.rs.html}
docs/migration-gpui.md         # 本文档
```

二进制名：`dy-live-tui`（不变）、`dy-live-gui`（新）。

---

## 3. 六个工作面

### ① 冻结现状
- master 上 fmt / clippy / test 全绿后提交，打 tag，再切迁移分支。
- 目的：TUI 最后一版随时可回退、可对照。

### ② 参考文档
- 按版本镜像 gpui-kit 官网（HTML + llms-full），精确记录版本对应关系。
- 抓 DTV 弹幕引擎、flick 的 libmpv 接入作为参考。

### ③ 工程结构
- core / tui / gui / danmaku-engine 四层，core 不依赖 UI。
- 现有测试与 fixture 跟随 core。

### ④ GPUI 界面
- Home（输入 + 历史）→ Resolve（清晰度表）→ Discover（分区/封面/滚动加载）→ Player → Settings。
- 组件映射见第 5 节。

### ⑤ libmpv 播放（rsmpv）
- 软件渲染 → GPUI `RenderImage`，保留外部 mpv 回退。
- 详见第 6 节。

### ⑥ 弹幕引擎
- 纯逻辑 crate + GPUI canvas 自绘，时钟跟 mpv 暂停冻结。
- 详见第 7 节。

---

## 4. 阶段与验收（M0–M6）

### M0 冻结 ✅ 已完成
- [x] `cargo fmt --check` / `cargo clippy --all-targets` / `cargo test` 全绿（88 passed）
- [x] 版本 `0.4.0`
- [x] master 提交 `a551f69`
- [x] tag `v0.4.0-tui`
- [x] 切出 `feat/gpui-mpv`
- [ ] （可选）push 到 origin —— 等用户确认

### M1 workspace 拆分 ✅ 已完成
- [x] `git mv`：core 5 个模块 + `danmaku/`，tui 4 个文件，fixtures 搬进 core
- [x] 新建根 `Cargo.toml`、`crates/core/Cargo.toml`、`crates/core/src/lib.rs`、`crates/tui/Cargo.toml`
- [x] TUI 内 `crate::douyin` / `crate::discover` / `crate::history` / `crate::danmaku` → `dy_live_core::…`
- [x] 删除 `crates/tui/src/main.rs` 里的 `mod` 声明
- [x] `refs/` 加入 `.gitignore`
- [x] `cargo build` / `cargo test --all` / `fmt` / `clippy -D warnings` 全绿
- 验收：`cargo run -p dy-live-tui` 行为与 `v0.4.0-tui` 一致（二进制名不变）。

### M2 GPUI Kit 外壳 ✅ 已完成（Player 页留给 M3）
- [x] `crates/gui`，依赖 `gpui-kit = "=1.2.0"`（升级自 0.12.0）
- [x] 启动配方：`gpui_kit::application().with_assets(...).run` → `gpui_kit::init(cx)` → `gpui_kit::open_window`（挂 `Root`）
- [x] 路由：Home / Loading / Resolve / Discover（Player 在 M3，Settings 在 M5）
- [x] Home：`Input` + `Button` + 历史列表（可点击打开、单条删除）
- [x] Resolve：自定义表格，列 = 档位/分辨率/协议/连通/延迟；点击选择
- [x] Discover：分区按钮 + 游戏子分区 + 房间列表 + 排序/刷新/下一批
- [x] 默认暗色模式 + 标题栏「浅色/暗色」切换
- [x] 键盘：Tab 找直播、Esc 返回、↑/↓ 选择、Enter 确认、r 下一批、Shift-R 重来、s 排序、p 播放
- [x] 错误/状态走底部状态栏（Notification 留到 M6）
- [ ] 历史多选 + `AlertDialog` 批量删除（单条删除已做，多选留到 M6）
- 验收：Wayland 实机上三个页面可交互；真实直播解析出 8 档清晰度并完成测速。
- 说明：播放暂时调用系统 `mpv` 进程（M3 换成 rsmpv 内嵌）。

### M2.5 状态机抽取 + 用户模拟测试 ✅ 已完成
- [x] `crates/gui/src/state.rs`：`AppState` / `Action` / `Effect` / `Snapshot`，不依赖 GPUI
- [x] `DyLive` 用 `Deref` 持有 `AppState`，只保留视图与副作用执行（spawn/播放/输入框）
- [x] 路由/解析/找直播的后台结果带 `request_id` / `probe_epoch`，迟到结果直接丢弃
- [x] 画面行数据（历史/清晰度/房间列表/分区栏）改由 `AppState::page()` 提供，渲染与测试同源
- [x] `crates/gui/tests/user_sim.rs`：48 个用户模拟用例，逐按键记录状态跳转和画面文本
- [x] 修复：离开解析页不取消任务、找直播 loading 卡死、`p` 跨页播放、子分区越界调用
- [x] 文档：`docs/user-sim-tests.md`（覆盖范围、不变量、已知问题），样例 trace `docs/user-sim-trace-example.md`
- 验收：`cargo test -p dy-live-gui --test user_sim` 全绿（离线）

### M3 libmpv 播放（rsmpv）✅ 功能完成，性能已优化
- [x] `rsmpv` 创建 handle，配置 `vo=libmpv`、`hwdec=auto-safe`、直播 cache、`--no-config` 策略
- [x] `render` feature：软件渲染 `Bgr0` → 补 alpha → `RenderImage` → `img()`
- [x] update 回调 + 条件变量唤醒渲染线程；GPUI 每帧取最新画面（丢旧帧）
- [x] 属性观察：`pause/time-pos/duration/volume/mute/paused-for-cache/eof-reached` + `dwidth/dheight`
- [x] 播放控制条：播放/暂停、音量 ±10/静音、清晰度切换、重连、全屏
- [x] 外部 mpv 回退：`DY_LIVE_MPV_MODE=external` 或内嵌初始化失败时自动走旧逻辑
- [x] 正确竖屏裁剪：按 `dwidth/dheight` 计算显示尺寸，视频容器 `overflow_hidden`
- [x] 无头自检：`dy-live-gui --probe <文件|直链> [out.ppm]`，不需要窗口
- [x] 渲染分辨率跟随窗口显示尺寸（1080p 源实际回读 447×794），换帧时 `drop_image` 释放旧纹理
- [x] 候选线路按档位内 **FLV 优先**（起播快、延迟低），HLS 兜底
- [x] 测速改为逐条异步：每条直链一个后台任务，结果回来一条更新一行，不再等整批 8s 超时
- [x] 软件缩放改 bilinear（`scale/dscale/cscale` + `sws-fast`），省掉默认 lanczos 的开销
- [x] release 实测（`scripts/perf-gui.sh`，多次 10–15s 采样）：1080×1920@60 单核 **46%–73%，典型 ≈60%**
- [x] 内存稳定：连续播放 RSS ~540 MiB（mpv 直播 cache 占大头），不再随帧数线性增长
- [ ] 真正的「单核 <20%」需要 GPU 零拷贝纹理导入；官方 GPUI 0.3.0 只接受 CPU 字节，记为后续项
- 排查开关：`DY_LIVE_DEBUG_MPV=1` 打印 `hwdec-current` / 渲染分辨率（本机为 `nvdec-copy`）。

### M4 弹幕引擎 ✅ 已完成
- [x] `crates/danmaku-engine`：轨道分配、追尾判定、排队、1.6s 超时丢弃、400 条 LRU 去重
- [x] scroll / top / bottom；固定弹幕独占轨道到期
- [x] 11 个单测：轨道不重叠、追不上、固定弹幕占轨、过期丢弃、去重、限速
- [x] 设置：字号 14–30、透明度 20%–100%、区域 25/50/75/100%、时长 5–20s、低配开关
- [x] GPUI canvas 自绘：`shape_line` 按 (文本, 颜色, 字号) 缓存宽度；四条偏移深色描边
- [x] 时钟只在播放时推进，`pause` 冻结（弹幕停在原地）
- [x] 弹幕 WebSocket 后台线程 → channel → 每帧推入引擎；在线人数显示在播放页头部
- [x] 视频区域内裁剪（不越过黑边）；白色为主，少量按用户哈希上色，礼物金色
- [x] 按用户确认：不需要右侧聊天框，也不需要屏蔽词
- 验收：单测全绿 + Wayland 实机验证（密度、速度、描边、中文渲染均正常）。

### M5 找直播 + 设置 ✅ 功能已满足（按用户确认）
- [x] 分区按钮 + 游戏子分区 + 排序/刷新/下一批（M2 已实现）
- [x] 文本房间列表满足使用；不需要封面异步 `Image` / 虚拟列表
- [x] 弹幕设置有运行时调项；不需要额外设置页持久化
- 验收：与 TUI 的分区/分页/去重逻辑一致。

### M6 收尾 ✅ 基本完成
- [x] 功能对照表逐项打勾（输入/解析/测速/播放/历史/找直播/弹幕/快捷键）
- [x] README 重写（GUI 为主，TUI 保留说明）
- [x] release 流水线：workspace + GUI 系统依赖，`v0.5.0-gpui` / `v0.5.1-gpui` 已产出 Linux/macOS 包
- [x] NOTICE/许可复核（core 仍含 AGPL 移植代码，已单独说明）
- [x] 性能验收：release 1080p60 实测 ≈60% 单核，内存稳定（见 M3）
- [x] 键盘控制对齐 TUI：j/k、g/G、h/l、`[`/`]`、x/Space、V、d/Del、f/p/r
- [x] 历史多选批量删除（x 标记、V 全选、d 删除，keymap 按页面拆 context）

---

## 5. 界面映射

| TUI | GPUI Kit |
| --- | --- |
| 输入页 + 历史 | `Input` + `Button` + `List` |
| 清晰度表 | `Table` / 自定义 `List` + 键盘动作 |
| 找直播 | `TabBar` + `Select` + 虚拟 `List` + `Image` |
| 历史多选删除 | `List` + `Checkbox` + `AlertDialog` |
| 状态/错误 | `StatusBar` / `Notification` |
| 播放页 | 视频 `img` + 弹幕 `canvas` + `Toolbar` + 右侧 `MessageScroller` |
| 键位 | j/k、g/G、x/Space、`[`/`]`、s、Enter、f/p/r 对齐 TUI |

---

## 6. 播放方案（rsmpv，软件渲染）

```
rsmpv::Mpv::builder()
  → set_property("vo", "libmpv") 等
  → RenderContext（sw surface）
  → update callback（mpv 渲染线程，只置原子标志 + 唤醒）
  → 主线程 render_sw → BGRA 帧
  → gpui::RenderImage → img().object_fit(Contain)
  → cx.notify()
```

- 为什么不用零拷贝：GPUI 不暴露外部纹理导入；flick 是 fork GPUI/blade 才做到的，升级成本高。

**硬解 ≠ 硬渲（重要，别混淆）：**

| 环节 | 能不能硬件 | 说明 |
| --- | --- | --- |
| 解封装 / 解码 `hwdec` | ✅ | libmpv 原生支持 NVDEC / VAAPI / VideoToolbox；设 `hwdec=auto-safe` 即可 |
| 视频输出 `vo` | ✅ | mpv 自己的 `vo=gpu-next` 要自己的窗口；嵌进别人 UI 时由宿主提供目标 |
| 呈现到 GPUI | ❌（GPUI 0.3.0） | GPUI 公开 API 只有 `paint_image(&RenderImage)`，`RenderImage` 只接受 CPU 字节；没有外部 GL/Vulkan 纹理导入 |

rsmpv 的 render API 有两条路：
- `new_software` / `render_software`：CPU 内存 RGBA/BGR0（第一版用这条）
- `new_opengl` / `new_opengl_drm`：画进宿主的 GL FBO，VAAPI 可 dmabuf 零拷贝

第二条卡在「最后一公里」：拿到 GL FBO 后，还要让 GPUI 把这张纹理合成上屏，而 GPUI 没有公开接口。
所以不是 rsmpv 不能硬解，而是 GPUI 暂时不让外部 GPU 画面接进它的渲染树。
第一版开 `hwdec=auto-safe` + 软件呈现（解码在 GPU、回读 CPU），用 M3 的 CPU/掉帧验收线决定要不要上零拷贝。
- 软件帧成本：1080p ≈ 8.3 MB/帧，60fps ≈ 500 MB/s 拷贝 + 上传；用 M3 验收线兜底。
- 回退：`DY_LIVE_MPV_MODE=external` 时走现在的 `Command::new("mpv")`。
- 许可：动态链接 libmpv 没问题；`rsmpv` MIT/Apache，`rsmpv-sys` ISC，libmpv 本体 LGPL/GPL 由系统包决定。

---

## 7. 弹幕设计（对标 DTV，按算法重写）

- 轨道高 `round(fontSize * 1.5)`；可见轨道数按显示区域算。
- 入轨条件：上一条已完全进场 + 留 18px 间隙，且按两者速度算「离场前不会追上」。
- 固定弹幕（top/bottom）独占轨道到到期。
- 实时排队：单条最多等 1.6s，超时丢弃（宁丢不滞后）。
- 400 条 ID LRU 去重。
- 低配模式：限制轨道数（12）与每秒放行数（24）。
- 测宽：一条弹幕 shape 一次，缓存宽度；动画只改 x。
- 时钟：播放时钟（mpv `pause` 冻结），不是裸 wall clock。

---

## 8. 风险

1. GPUI Kit 迭代快 → 精确 pin，只用当前锁定版本（1.2.0）文档里存在的 API；升级单独 PR。
2. Wayland + 软件帧 CPU → 验收线 + 降采样开关。
3. GPUI 文本无 stroke、中文字体 fallback → 自绘描边 + 显式字体配置，需实机调。
4. `rsmpv` 较新（0.2.1）→ 只依赖 client/render 两个稳定 API；出问题退回手写 FFI，上层不变。
5. 抖音协议变更 → core 已隔离，迁移期间不动。
6. DTV 无 LICENSE → 只参考算法，禁止复制。

---

## 9. 常用命令

```bash
# 构建 / 测试
cargo build
cargo test --all
cargo fmt --all
cargo clippy --all-targets -- -D warnings

# TUI
cargo run -p dy-live-tui -- --help

# GUI（M2 之后）
cargo run -p dy-live-gui

# 无头测试（不需要窗口）
cargo test -p dy-live-gui --test user_sim      # 状态机 / 用户模拟
cargo test -p danmaku-engine                   # 弹幕轨道逻辑
cargo test -p dy-live-gui --test playback_probe # libmpv 软件渲染 → PPM
ffmpeg -hide_banner -loglevel error -y -f lavfi -i testsrc=size=640x360:rate=30 -t 3 -pix_fmt yuv420p -c:v libx264 /tmp/probe.mp4
./target/debug/dy-live-gui --probe /tmp/probe.mp4 /tmp/probe.ppm   # 手动自检

# 真实窗口冒烟（Wayland + niri + grim + wtype；无桌面自动跳过）
scripts/gui-smoke.sh
scripts/gui-smoke.sh --headless
cargo test -p dy-live-gui --test gui_smoke -- --test-threads=1

# release 性能采样（本地 1080x1920@60）
cargo build --release -p dy-live-gui
scripts/perf-gui.sh

# 本地看参考文档
python3 -m http.server -d refs/gpui-kit/1.2.0/html 8000
# 然后打开 http://localhost:8000/docs/getting-started.html

# 重新抓 gpui-kit 文档（版本变了再改版本号）
curl -s https://gpui-kit.com/sitemap.xml | grep -o '<loc>[^<]*</loc>' | sed 's#</\?loc>##g' > refs/gpui-kit/1.2.0/urls.txt
```

---

## 10. 已完成变更记录

| 日期 | 内容 |
| --- | --- |
| 2026-12-01 | master 提交 `a551f69`，tag `v0.4.0-tui`，切出 `feat/gpui-mpv` |
| 2026-12-01 | 下载 gpui-kit 0.12.0 全站 388 页 + llms-full；抓 DTV/flick/rsmpv 参考 |
| 2026-12-01 | M1：文件搬入 `crates/core`、`crates/tui`，workspace 编译/测试全绿 |
| 2026-12-01 | 新增本文档 + `refs/` gitignore + 参考文档 VERSION 记录 |
| 2026-12-01 | M2：`crates/gui`（GPUI Kit 0.12.0）Home/Resolve/Discover 跑通，默认暗色，实机验证解析与测速 |
| 2026-12-01 | M2.5：GUI 状态机抽到 `state.rs`，新增 48 个用户模拟用例（`tests/user_sim.rs`） |
| 2026-12-01 | M3：rsmpv 内嵌播放 + 软件帧 + 控制条 + 外部 mpv 回退 + `--probe` 无头自检 |
| 2026-12-01 | M4：`danmaku-engine`（11 测试）+ GPUI canvas 弹幕 + 设置行 + 暂停冻结 |
| 2026-12-30 | 升级 gpui-kit 0.12.0 → 1.2.0（底层官方 gpui 0.3.0）；`open_window` 改异步 `detach_and_log_err`，文档/测试更新 |
| 2026-12-01 | GUI 冒烟测试抽象进 `tests/common/desktop.rs`，新增 `scripts/gui-smoke.sh` / `perf-gui.sh` |
| 2026-12-01 | 播放优化：按显示尺寸降采样 + bilinear + 换帧释放纹理，1080p60 从 105% 降到 ~60% 单核 |
| 2026-12-01 | 版本 `0.5.0`；CI 全绿（check + 无头播放 + release 构建）；tag `v0.5.0-gpui` 存档 |
| 2026-12-01 | 键盘控制对齐 TUI（vim）：历史导航 j/k/g/G/x/Space/V/d，找直播 h/l/`[`/`]`，清晰度 g/G/f/p/r，播放 Space/f |
| 2026-12-01 | 线路探测改逐条异步回填；同档位 FLV 优先（core `sdk_candidates` 排序） |
| 2026-12-01 | 版本 `0.5.1`；CI 全绿；tag `v0.5.1-gpui` 存档（vim 键位 + 异步测速 + FLV 优先） |

---

## 11. CI / CD

- **CI**（`.github/workflows/ci.yml`）
  - `check`：安装 libmpv / Wayland / Vulkan 等依赖 → fmt → clippy `-D warnings` → `cargo test --all`
    - `playback_probe` 在 CI 里真跑（解析本地 testsrc 视频）
    - `gui_smoke` 检测不到 Wayland 时自动打印原因并跳过
  - `playback`：debug 构建 GUI → `ffmpeg testsrc` 生成 3 秒视频 → `--probe` 校验 640×360 帧 → `cargo build --release --locked`
  - 支持 `workflow_dispatch`；网络测试只在手动触发时跑，且 `continue-on-error`
- **CD**（`.github/workflows/release.yml`）
  - tag `v*` 或手动触发；Linux x86_64 / aarch64 打 **TUI + GUI**，macOS 只打 TUI
  - 手动触发可传 `publish=false`，只验证构建、不创建 Release
  - 产物命名 `dy-live-<target>.tar.gz` + `.sha256`，汇总到 `SHA256SUMS.txt`
- **存档**：
  - `v0.5.0-gpui` = GPUI Kit + 内嵌 libmpv + 弹幕的中间版本。
  - `v0.5.1-gpui` = 键盘控制对齐 TUI（vim）+ 逐条异步测速 + 同档位 FLV 优先。
  - `v0.6.0` = GPUI Kit 1.2.0（gpui 0.3.0）并入 `master` 主线 + 弹幕透明度修复（缓存 key 含 alpha、调色板 0xRRGGBBAA）。
  - `v0.6.1` = 弹幕字体统一（measure/paint 同一显式 Font，修「有的描边加粗」）+ 含 emoji 的弹幕不再叠 4 遍描边。
