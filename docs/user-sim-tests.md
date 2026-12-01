# GUI 用户模拟测试（状态机追踪）

> 目标：把「用户点了什么 / 输入了什么」和「状态跳到哪一页、页面显示什么」连起来测。
> 不是为了覆盖率，而是为了抓住页面之间互相打架的逻辑。

## 怎么跑

```bash
# 只跑用户模拟（48 个用例，完全离线，毫秒级）
cargo test -p dy-live-gui --test user_sim

# 看某一条用例的完整状态追踪
DY_SIM_TRACE=1 cargo test -p dy-live-gui --test user_sim page_model_tracks_every_screen -- --exact --nocapture

# 全部
cargo test --all
```

一次完整的五页追踪样例见 [`user-sim-trace-example.md`](user-sim-trace-example.md)。

## 结构

```
crates/gui/src/state.rs         纯状态机（不 import 任何 GPUI 类型）
crates/gui/src/app.rs           GPUI 视图：把事件翻译成 Action/输入，执行 Effect，渲染
crates/gui/tests/common/mod.rs  Sim 驱动器 + 测试数据 + 不变量
crates/gui/tests/user_sim.rs    用例：输入 / 按键 / 点击 → 断言跳转与画面
```

### 为什么先抽 `state.rs`

原来的 `DyLive` 把「页面路由 + 解析/找直播的异步状态」和 `Window`/`Context` 缠在一起，
没法在没有窗口的环境里模拟。现在：

- `AppState` 持有 `screen / input / history / room / cands / sel / disc / status / error`；
- 事件入口是 `dispatch(Action)`、`begin_resolve()`、`load_category()` 等；
- 状态机只吐 `Effect`（`Resolve` / `Reprobe` / `FetchPage` / `Play` / `FocusInput` …），
  由 `DyLive::run()` 执行；
- 后台结果通过 `on_resolve` / `on_probes` / `on_page` 回灌，带 request id / epoch 防串台；
- `AppState::page()` 是**渲染层和测试共用的画面模型**，`render_home/quality/discover`
  直接从它取行数据，避免「测试断言的和实际画的不一样」。

### Sim 的每一步

`Sim` 每执行一个动作就记一条 `Step`：

| 字段 | 内容 |
| --- | --- |
| `action` | 人类可读的动作（`点击分区「游戏」`、`输入字符 '4'` …） |
| `screen` | 跳转后的页面 |
| `effects` | 这一步状态机要求视图做的事 |
| `page` | 当时画面的文本快照（`state.page()`） |
| `violations` | 这一步破坏的状态不变量 |

测试失败时直接把整条 trace 打出来，`allow("…")` 可以显式接受已知问题。

## 覆盖范围

### 输入页 / 解析

- 逐字符输入、退格、清空；空历史启动
- 非法输入 → 留在 Home + 错误，不产生 `Resolve`
- URL 归一化 → 只拿房间号去解析
- 回车 → Loading（`Resolve` 效果）
- 解析成功 → Quality（先显示「探测中…」，再回填测速结果）
- 解析失败 → Home + `error` / `status`
- **解析中 Esc/Tab → 任务取消，迟到的结果不能把用户弹回 Quality**
- 点历史行重新打开

### 清晰度页

- ↑/↓ 夹住边界；选中行渲染
- 回车 / `p` → `Play` 效果（带 url / 窗口标题 / 房间号 / 档位）
- 内嵌播放启动 → Player + 记历史
- 外部 mpv：退出码 0 才记历史
- 重测（`r`）→ `Reprobe`；离开页面后迟到的探测结果被丢弃
- 重新解析（`Shift-R`）→ Loading
- 空候选列表不 panic、回车不产生播放
- **不在 Quality 页按 `p` 不能偷偷播上一轮的候选**

### 找直播

- Tab → Discover + 首个分区第 0 页请求；加载中状态
- 第一页按人数降序、光标落第一条
- 点分区 / 游戏子分区 → 对应的 key / partition id / ptype
- 子分区只在「游戏」生效，下标夹住
- 光标夹住边界
- 排序切换保持光标在同一间房（不是同一行号）
- `r` 追加下一页（offset / append）并按房间号去重
- 加载中按 `r` 不重复请求；已看完 / 热榜回退不能翻页
- 回车打开房间 → `SetInput` + `Resolve` → Loading
- 错误页展示；刷新清空旧列表
- **离开再回来不会永远卡在「加载中…」**
- 切分区后旧请求的迟到结果被丢弃；同分区回来复用缓存

### 播放页

- Player 上回车 → `TogglePause`、`Shift-R` → `ReloadPlayer`
- Esc → Home + `LeavePlayer`

## 每步都检查的不变量

1. `Quality` 页必须有 `room` 和候选；
2. `Loading` 页不能还挂着上一轮候选；
3. 候选光标不能越界；空列表时 `sel == 0`；
4. 分区下标 < 8；游戏子分区 ≤ 9；
5. 房间列表非空时 `cursor` 必须落在列表里；
6. `Discover` 页必须知道自己的分区 key。

## 这次找出来的问题

### 已修（抽状态机时一起修掉，并有用例守住）

| # | 问题 | 用例 |
| --- | --- | --- |
| 1 | 解析中按 Esc/Tab 离开，原任务不取消；几秒后页面被迟到的结果切回 Quality | `leaving_loading_drops_late_resolve_result` / `tab_during_loading_cancels_resolve` |
| 2 | 找直播翻页请求在途时离开，`loading` 永远为 true；再回来显示「加载中…」，`下一批` 永远无效 | `reopening_discover_does_not_stick_on_loading` |
| 3 | `p`（PlayAction）没有页面判断，在首页/找直播页按 p 会播上一轮的候选 | `p_only_plays_on_quality_page` |
| 4 | `change_sub` 不判断当前分区（UI 藏了按钮，但状态层可被任意调用） | `subpartition_click_is_noop_outside_game` |
| 5 | 离开清晰度页后迟到的重测结果会写回列表 | `leaving_quality_stops_late_probe_results` |
| 6 | 切换分区后旧分页结果靠 `request_id` 丢弃（保留原实现，补用例） | `switching_category_drops_old_page` |

### 未修（需要产品决定）

| # | 问题 | 说明 |
| --- | --- | --- |
| 1 | 内嵌播放一创建成功就记历史 | 外部 mpv 是「退出码 0」才记；内嵌播放即使解码失败也已经进了历史。见 `app.rs::start_play` |
| 2 | 非法输入不清空上一轮的 `room/cands` | 只设了 `error` 回 Home；因为 `p` 已加页面判断，暂无症状，但状态是脏的 |
| 3 | `seen` 字段只写不读 | GUI 的去重靠 `rooms` 里的 rid；`seen` 是 TUI 遗留，建议删掉或按 TUI 的语义用起来 |
| 4 | 从找直播进入房间后 Esc 回 Home，而不是回找直播 | 页面栈只有一层「返回」，会丢上下文 |
| 5 | TUI 可能存在同样的「找直播 loading 卡死」 | TUI 的 `open_discover` 同样只在 key 变化时重拉；补 TUI 用例时要先验证（`crates/tui` 已经预留了 `offline` / `feed` 注入接口） |

## 加一条新用例

```rust
#[test]
fn my_case() {
    let mut sim = Sim::new();          // 或 Sim::with_history(&[("333", "主播C", "标题C")])
    sim.type_text("456497901213");
    sim.submit();
    sim.resolve_ok(room(), three_cands(), vec![probe_ok(200, 1); 3]);

    sim.press(Action::Confirm, "Enter");
    sim.want_screen(Screen::Quality);
    sim.want_page(">0  origin 原画");

    sim.embedded_play_starts();
    sim.want_screen(Screen::Player);
    sim.finish();                       // 有不变量破坏会打印整条 trace
}
```
