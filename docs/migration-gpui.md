# dy-live 迁移到 GPUI Kit + libmpv：计划与进度

> 这份文档是迁移的唯一事实来源。上下文被压缩后，先读这里，再动代码。
>
> 最后更新：2026-12-01
> 当前分支：`feat/gpui-mpv`（从 `master` 的 `v0.4.0-tui` 切出）
> 当前阶段：**M2 已完成**，下一步 **M3（rsmpv 内嵌播放）**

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
| `gpui-kit` | **`=0.12.0`**（2026-11-30） | 一周一版，必须精确锁，不跟着 `cargo update` 漂 |
| 底层 GPUI | `gpui-pre =0.3.15` | 由 gpui-kit 0.12.0 精确锁定，不要单独声明 |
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
  gpui-kit/0.12.0/{html,llms.txt,llms-full.txt,urls.txt}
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
- [x] `crates/gui`，依赖 `gpui-kit = "=0.12.0"`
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

### M3 libmpv 播放（rsmpv）
- [ ] `rsmpv` 创建 handle，配置 `vo=libmpv`、`ao`、直播 cache、`--no-config` 策略
- [ ] `render` feature：软件渲染 surface → BGRA/RGBA → `RenderImage` → `img()`
- [ ] update 回调 → 原子标志 + 唤醒 GPUI（`AsyncApp`），主线程合并到刷新率
- [ ] 属性观察：`time-pos/pause/volume/mute/eof-reached/idle-active/video-params/cache-buffering-state`
- [ ] 播放控制条：播放/暂停、音量/静音、清晰度切换、重连、全屏
- [ ] 外部 mpv 回退开关（缺 libmpv 时走旧逻辑）
- 验收：真实直播连续 30 分钟；1080p60 额外 CPU < 单核 20%，掉帧 < 1%；超线先降渲染分辨率（`sw_size` 720p）。

### M4 弹幕引擎
- [ ] `crates/danmaku-engine`：轨道分配、碰撞、排队、去重、scroll/top/bottom
- [ ] 单测覆盖：轨道不重叠、追不上、固定弹幕占轨、过期丢弃、LRU 去重
- [ ] 设置：字号 14–30、透明度 0.2–1、区域 25/50/75/100%、时长 5–20s、颜色、描边、平台彩色、低配、屏蔽词
- [ ] GPUI canvas 自绘：`shape_line` 测宽并缓存；描边 = 深色偏移多次绘制
- [ ] 时钟跟 mpv `pause` 冻结；恢复后继续
- [ ] 右侧聊天栏（虚拟列表，自动贴底；用户上滑时不抢）
- [ ] 礼物/在线人数走系统行，不进滚动弹幕
- 验收：单测全绿 + 录屏看观感（密度、速度、描边、中文渲染）。

### M5 找直播 + 设置
- [ ] `TabBar` 分区 + `Select` 游戏子分区 + 排序切换
- [ ] 虚拟列表 + 封面异步 `Image` + 滚动加载
- [ ] 设置持久化（配置文件，替代 TUI 的 cache 约定）
- 验收：与 TUI 的分区/分页/去重逻辑一致。

### M6 收尾
- [ ] 功能对照表逐项打勾（输入/解析/测速/播放/历史/找直播/弹幕/快捷键）
- [ ] README 重写（GUI 为主，TUI 保留说明）
- [ ] release 流水线：workspace + GUI 系统依赖
- [ ] NOTICE/许可复核（core 仍含 AGPL 移植代码）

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
| 呈现到 GPUI | ❌（0.12.0） | GPUI 公开 API 只有 `paint_image(&RenderImage)`，`RenderImage` 只接受 CPU 字节；没有外部 GL/Vulkan 纹理导入 |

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

1. GPUI Kit 迭代快 → 精确 pin，只用 0.12.0 文档里存在的 API；升级单独 PR。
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

# 本地看参考文档
python3 -m http.server -d refs/gpui-kit/0.12.0/html 8000
# 然后打开 http://localhost:8000/docs/getting-started.html

# 重新抓 gpui-kit 文档（版本变了再改版本号）
curl -s https://gpui-kit.com/sitemap.xml | grep -o '<loc>[^<]*</loc>' | sed 's#</\?loc>##g' > refs/gpui-kit/0.12.0/urls.txt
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
