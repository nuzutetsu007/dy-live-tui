# AGENTS.md

给在这个仓库里工作的 agent 的速查。完整设计与迁移历史见 `docs/migration-gpui.md`，
用户文档见 `README.md`。文档偶尔滞后（测试数量、旧键位），行为以代码和 `.github/workflows/` 为准。

## 分支与边界

- 当前开发分支是 `feat/gpui-mpv`；`master` 是 TUI-only 的 `v0.4.0-tui` 冻结快照。GUI 改动不要进 `master`。
- workspace：
  - `crates/core`：解析 / a_bogus 签名 / 找直播 / 历史 / 弹幕协议，无 UI。
  - `crates/tui`：旧 ratatui 前端，保留且必须始终能编、能测；不要顺手重构。
  - `crates/gui`：GPUI Kit 桌面端（当前重点）。
  - `crates/danmaku-engine`：纯弹幕轨道 / 排队 / 去重逻辑，无 UI、无依赖。
- 产物：`dy-live-gui`、`dy-live-tui`。Windows 不支持（TUI 播放走 Unix socket），发布矩阵只有 Linux 和 macOS。

## 常用命令

```bash
# 本地默认只覆盖 core / tui / danmaku-engine（Cargo.toml 的 default-members），
# 不会构建或运行 gpui，避免弹真实窗口
cargo clippy --all-targets -- -D warnings
cargo test

# CI 同款顺序：fmt -> clippy -> test（显式 --workspace，包含 gpui）
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked

# 单测 / 单用例
cargo test -p dy-live-gui --test user_sim
DY_SIM_TRACE=1 cargo test -p dy-live-gui --test user_sim <name> -- --exact --nocapture
cargo test -p danmaku-engine
cargo test -p dy-live-gui --test playback_probe     # 无 ffmpeg 自动跳过

# 桌面冒烟 / 性能
scripts/gui-smoke.sh                 # 无头 +（有桌面时）真实窗口
scripts/gui-smoke.sh --headless      # CI / 无桌面
cargo test -p dy-live-gui --test gui_smoke -- --test-threads=1

cargo build --release -p dy-live-gui
scripts/perf-gui.sh                  # 1080x1920@60 CPU/内存采样

# 手动跑
cargo run -p dy-live-gui
cargo run -p dy-live-tui -- --help
DY_LIVE_AUTOPLAY=/tmp/video.mp4 cargo run -p dy-live-gui   # 跳过网络直接进播放页
./target/debug/dy-live-gui --probe video.mp4 out.ppm       # 无窗口播放自检
```

## 系统依赖与版本

- GUI 链接系统 libmpv：按 README / CI 的 apt 列表装 `libmpv-dev`、Wayland/xkbcommon、
  Vulkan、fontconfig/freetype、ALSA、clang/pkg-config。缺 libmpv 时连 `cargo test --all` 都会链接失败。
- Rust ≥ 1.92。`gpui-kit = "=1.2.0"`（对应官方 gpui 0.3.0）、
  `rsmpv = "=0.2.1"` + `features = ["render"]`、`image = 0.25` 都是**故意精确锁**的；
  升级必须单独验证，并只使用该版本存在的 API。
- GPUI Kit 1.2.0 的文档镜像在 `refs/gpui-kit/1.2.0/`（gitignored，本地有才查）。

## GUI 架构（改代码前先看）

- `crates/gui/src/state.rs` 是纯状态机，**不允许 import GPUI**。页面路由、选择、历史导航、
  解析/找直播状态都放这里；`app.rs` 只做「事件 → Action/输入」「执行 `Effect`」「渲染」。
- `AppState::page()` / `Snapshot` 是渲染和测试共用的画面模型；加字段或行时两边一起改。
- `crates/gui/src/lib.rs` 只导出 `state`；`app` / `player` 只在 bin 里编译（需要窗口和 libmpv）。
- 所有后台结果都带 `resolve_id` / `probe_epoch` / `disc.request_id`，用 epoch/request id 丢弃过期结果。
  新增异步路径必须沿用，否则切页或重新解析后会串台。
- 加键盘功能的顺序：`state.rs` 加 `Action` + 测试 → `main.rs` 绑 context → `app.rs` 加 `on_action`。
  GPUI 里**无 context 的 keybinding 会压过 Input 的按键**，单字母必须限定 context；
  现有 context：`DyLive`、`History`、`Page`、`Quality`、`Discover`、`Player`。

## 播放、弹幕、探测

- `rsmpv` 软件渲染：`Bgr0` 帧要手动把 alpha 填 255；每帧 new `RenderImage` 后必须
  `window.drop_image(old)`，否则纹理图集持续增长。渲染目标跟随窗口显示尺寸，别按源分辨率回读。
- `Player` 的字段顺序有析构语义：`render` 必须声明在 `mpv` 之前（先释放渲染器再停播放器），
  不要重排。
- GPUI 0.12 只收 CPU 字节，没有 GPU 零拷贝纹理导入；`hwdec=auto-safe` 仍是
  「GPU 解码 + 拷回 CPU」。优化方向是降采样 / 更便宜的 scaler，别声称能做到零拷贝。
- 探测：`douyin::probe` 是阻塞 ureq（8s 超时，只有传输错误重试 1 次）。GUI 的 `start_probes`
  给每条 URL 一个后台任务，`on_probe` 逐条回填；不要在 UI 线程或单批 `join` 里等。
  候选排序同一档位 **FLV 在前**（`sdk_candidates`），不要改回 HLS 优先。
- 弹幕：`danmaku-engine` 只做轨道逻辑；时钟跟 mpv `pause` 冻结。产品已确定不要聊天面板/屏蔽词，
  不要加回来。

## 测试约定

- 逻辑优先写 `state.rs` + `tests/user_sim.rs`（`tests/common/mod.rs` 的 `Sim` 驱动器），
  不要用 wtype/截图测状态机。
- 真实窗口测试复用 `tests/common/desktop.rs`（按 pid 找窗口、wtype、grim PPM、像素统计），
  不要手写 `niri msg`/`wtype` 流程。它只支持 **niri + grim + wtype**，没有 Wayland 时自动跳过；
  多个 GUI 用例要串行。
- `gui_smoke` / `playback_probe` 在缺依赖时自动跳过，这是预期行为，不要改成 panic。
- 真实网络测试是 `#[ignore]`：`cargo test -- --ignored`，需要房间正在直播（`DY_TEST_RID` 覆盖样本房间）。
  手动 dispatch CI 时这条通常会失败（样本房间可能下播），有 `continue-on-error`，是预期噪音。

## CI / 发布

- CI 的 `push` 只监听 `master`，往 `feat/gpui-mpv` push **不会**自动跑。手动触发：
  `gh workflow run ci.yml --ref feat/gpui-mpv`，再 `gh run watch <id>`。
- CI = fmt → clippy `-D warnings` → `cargo test --all --locked`；另一个 job 做 debug GUI +
  ffmpeg `--probe` 帧校验 + `cargo build --release --locked`。
- 发布：tag `v*` 触发 `release.yml`。Linux x86_64/aarch64 打 TUI+GUI，macOS arm 只打 TUI；
  产物 `dy-live-<target>.tar.gz` + `.sha256` + `SHA256SUMS.txt`。手动构建可传 `publish=false`。

## 环境变量与缓存

- GUI：`DY_LIVE_AUTOPLAY`（直接播本地文件/直链）、`DY_LIVE_MPV_MODE=external`、
  `DY_LIVE_DEBUG_MPV=1`、`DY_LIVE_DANMAKU_LOW_PERF=1`。
- TUI：`DY_LIVE_MPV_ARGS`、`DY_LIVE_DEBUG=1`。
- 测试：`DY_TEST_RID`、`DY_SIM_TRACE=1`。
- 缓存/历史：`${XDG_CACHE_HOME:-~/.cache}/dy-live-tui/`（`history.tsv`、`discover-*.json`）。
  测试用 `History::load_from` 或临时 `XDG_CACHE_HOME` 隔离，别写用户真实缓存。

## 许可（容易踩）

- `crates/core` 的弹幕协议是 PureLive（AGPL-3.0）的逐位移植，文件映射见 `NOTICE.md`。
  不要移除/改写许可说明，也不要声称 core 是纯 MIT。
- `refs/dtv` 没有 LICENSE：只参考算法和交互，禁止复制代码。
