//! 应用根视图：页面路由 + 解析/找直播的异步状态。

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::danmaku::{paint_items, DanmakuCache, DanmakuText};
use crate::player::{fmt_time, Player};
use danmaku_engine::{Config as DanmakuConfig, Engine, Item as DanmakuItem, Mode as DanmakuMode};
use dy_live_core::danmaku as live_danmaku;
use dy_live_core::discover;
use dy_live_core::douyin;
use dy_live_core::history::{self, History};
use dy_live_gui::state::{Action, AppState, Effect, Screen};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme as _, Sizable as _};
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// 覆盖层鼠标静止多久后自动隐藏（YouTube 大约 3 秒）。
const CONTROLS_IDLE: Duration = Duration::from_millis(2600);
/// 单击 / 双击判定的等待时间。
const CLICK_DELAY: Duration = Duration::from_millis(280);

actions!(
    dylive,
    [
        GoHomeAction,
        OpenDiscoverAction,
        MoveUpAction,
        MoveDownAction,
        MoveFirstAction,
        MoveLastAction,
        PrevCategoryAction,
        NextCategoryAction,
        PrevSubAction,
        NextSubAction,
        ConfirmAction,
        ReloadAction,
        LoadMoreAction,
        SortAction,
        PlayAction,
        ForcePlayAction,
        HistoryExitAction,
        HistoryToggleMarkAction,
        HistoryMarkAllAction,
        HistoryDeleteAction,
        EscapeAction,
        FullscreenAction,
        DanmakuSettingsAction,
        SeekBackAction,
        SeekForwardAction,
        SeekBackSmallAction,
        SeekForwardSmallAction,
        VolumeUpAction,
        VolumeDownAction,
        MuteAction,
        DanmakuToggleAction
    ]
);

/// 弹幕 WebSocket 的后台线程 + 接收端。
struct ChatFeed {
    rx: Receiver<live_danmaku::ws::Notice>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// 找直播页状态在 `state::DiscoverState` 里。
pub struct DyLive {
    input: Entity<InputState>,
    focus_handle: FocusHandle,
    focused_once: bool,
    state: AppState,

    player: Option<Player>,
    player_frame: Option<Arc<RenderImage>>,

    danmaku: Engine,
    danmaku_config: DanmakuConfig,
    dm_cache: Rc<RefCell<DanmakuCache>>,
    dm_clock_ms: f64,
    dm_last_tick: Option<Instant>,
    dm_seq: u64,
    chat: Option<ChatFeed>,
    dm_status: String,
    online: Option<u64>,
    dm_settings_open: bool,
    /// `c` 开关：关掉后不再绘制弹幕（引擎照常跟时钟走）。
    dm_on: bool,

    /// 播放页覆盖层（顶部标题 + 底部控制条）是否可见。
    controls_visible: bool,
    /// 覆盖层自动隐藏的截止时间。
    controls_deadline: Option<Instant>,
    top_hovered: bool,
    bottom_hovered: bool,
    /// 单击 / 双击消歧：每次点击自增，延迟任务发现代过期就放弃。
    click_epoch: u64,
    /// 进度条在窗口坐标系里的位置（`canvas` prepaint 时写入）。
    seek_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,

    resolve_task: Option<Task<()>>,
    /// 每条候选直链一个探测任务：谁先回来谁先填进列表，不再等整批。
    probe_tasks: Vec<Task<()>>,
    discover_task: Option<Task<()>>,
    play_task: Option<Task<()>>,

    _input_sub: Subscription,
}

impl std::ops::Deref for DyLive {
    type Target = AppState;
    fn deref(&self) -> &AppState {
        &self.state
    }
}

impl std::ops::DerefMut for DyLive {
    fn deref_mut(&mut self) -> &mut AppState {
        &mut self.state
    }
}

fn chat_status_text(status: &live_danmaku::ws::Status) -> String {
    use live_danmaku::ws::Status;
    match status {
        Status::Connecting { attempt, host } => {
            format!("弹幕连接中（第 {attempt} 次 · {host}）")
        }
        Status::Connected => "弹幕已连接".into(),
        Status::Retry {
            attempt,
            wait,
            reason,
        } => format!("弹幕重连（第 {attempt} 次，{}s）：{reason}", wait.as_secs()),
        Status::GaveUp { reason } => format!("弹幕断开：{reason}"),
    }
}

/// 大部分弹幕保持白色，少量按用户哈希上色，避免整屏花。
fn chat_color(seed: &str) -> u32 {
    const PALETTE: [u32; 6] = [
        0xFFFF_FFFF,
        0xFFE0_66FF,
        0x7FDB_FFFF,
        0xFF9E_C4FF,
        0x9AE6_B4FF,
        0xD6BC_FAFF,
    ];
    let mut hash = 2_166_136_261u32;
    for byte in seed.bytes() {
        hash ^= byte as u32;
        hash = hash.wrapping_mul(16_777_619);
    }
    if hash % 10 < 7 {
        0xFFFF_FFFF
    } else {
        PALETTE[(hash as usize / 10) % PALETTE.len()]
    }
}

/// 弹幕统一用主题字体 + SEMIBOLD。
///
/// 显式构造并同时传给 `measure`（帧回调，环境文本样式是空的 `.SystemUIFont`）
/// 和 `paint_items`（canvas，继承根 surface 的主题字体），避免两边解析出不同的
/// 字体族/字重导致正文与描边字形不一致。每次从当前主题取，主题字体变化后新 key 自然失效。
fn dm_text(cx: &App, font_size: f32) -> DanmakuText {
    let mut font = gpui_kit::font(cx.theme().font_family.clone());
    font.weight = FontWeight::SEMIBOLD;
    DanmakuText {
        font,
        font_size: px(font_size),
    }
}

/// 播放器覆盖层上的半透明按钮：白字、悬停微亮，不跟主题走。
fn chrome_button(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Button {
    Button::new(id)
        .small()
        .custom(
            ButtonCustomVariant::new(cx)
                .foreground(gpui_kit::white())
                .hover(rgba(0xFFFFFF26).into())
                .active(rgba(0xFFFFFF3D).into()),
        )
        .label(label)
}

impl DyLive {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let history = History::load();
        let first_rid = history.entries().first().map(|e| e.rid.clone());
        let mut state = AppState::new(history);
        if let Some(rid) = first_rid.clone() {
            state.set_input(rid);
        }

        let input = cx.new(|cx| {
            let mut input =
                InputState::new(window, cx).placeholder("房间号或链接，例如 456497901213");
            if let Some(rid) = first_rid.clone() {
                input = input.default_value(rid);
            }
            input
        });

        let input_sub = cx.subscribe_in(
            &input,
            window,
            |this, input, event, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    let value = input.read(cx).value();
                    this.input
                        .update(cx, |s, cx| s.set_value(value.clone(), window, cx));
                    this.state.set_input(value);
                    let mut fx = Vec::new();
                    this.state.begin_resolve(&mut fx);
                    this.run(fx, window, cx);
                }
                InputEvent::Change => {
                    this.state.set_input(input.read(cx).value());
                }
                _ => {}
            },
        );

        let danmaku_config = if std::env::var("DY_LIVE_DANMAKU_LOW_PERF")
            .map(|value| value == "1")
            .unwrap_or(false)
        {
            DanmakuConfig::low_perf()
        } else {
            DanmakuConfig::default()
        };
        let danmaku = Engine::new(danmaku_config.clone());

        let mut app = Self {
            input,
            focus_handle: cx.focus_handle(),
            focused_once: false,
            state,
            player: None,
            player_frame: None,
            danmaku,
            danmaku_config,
            dm_cache: Rc::new(RefCell::new(DanmakuCache::default())),
            dm_clock_ms: 0.0,
            dm_last_tick: None,
            dm_seq: 0,
            chat: None,
            dm_status: String::new(),
            online: None,
            dm_settings_open: false,
            dm_on: true,
            controls_visible: true,
            controls_deadline: None,
            top_hovered: false,
            bottom_hovered: false,
            click_epoch: 0,
            seek_bounds: Rc::new(RefCell::new(None)),
            resolve_task: None,
            probe_tasks: Vec::new(),
            discover_task: None,
            play_task: None,
            _input_sub: input_sub,
        };

        // 冒烟测试入口：直接播放本地文件/直链，跳过网络解析。
        if let Ok(url) = std::env::var("DY_LIVE_AUTOPLAY") {
            match Player::new(url, "本地自动播放".into()) {
                Ok(player) => {
                    app.player = Some(player);
                    app.screen = Screen::Player;
                    app.status = "本地自动播放".into();
                    app.controls_visible = true;
                    app.controls_deadline = Some(Instant::now() + CONTROLS_IDLE);
                    window.focus(&app.focus_handle, cx);
                    cx.on_next_frame(window, |this, window, cx| this.pump_frames(window, cx));
                }
                Err(err) => app.error = Some(format!("autoplay 失败: {err}")),
            }
        }

        app
    }

    // ---------------------------------------------------------------- 副作用执行

    /// 执行状态机吐出的效果。
    fn run(&mut self, fx: Vec<Effect>, window: &mut Window, cx: &mut Context<Self>) {
        for effect in fx {
            match effect {
                Effect::CancelResolve => {
                    self.resolve_task = None;
                    self.probe_tasks.clear();
                }
                Effect::CancelDiscover => self.discover_task = None,
                Effect::LeavePlayer => self.leave_player(window),
                Effect::FocusRoot => window.focus(&self.focus_handle, cx),
                Effect::FocusInput => self.input.update(cx, |input, cx| input.focus(window, cx)),
                Effect::SetInput(text) => {
                    self.state.input = text.clone();
                    self.input
                        .update(cx, |input, cx| input.set_value(text.clone(), window, cx));
                }
                Effect::Resolve { request_id, rid } => self.spawn_resolve(request_id, rid, cx),
                Effect::Reprobe { epoch, urls } => self.spawn_probe(epoch, urls, cx),
                Effect::FetchPage {
                    request_id,
                    key,
                    id,
                    ptype,
                    offset,
                    append: _,
                    fresh,
                } => self.spawn_page(request_id, key, id, ptype, offset, fresh, cx),
                Effect::Play {
                    url,
                    title,
                    rid,
                    nick,
                    room_title,
                    quality,
                } => self.start_play(url, title, rid, nick, room_title, quality, window, cx),
                Effect::TogglePause => {
                    if let Some(player) = self.player.as_ref() {
                        player.toggle_pause();
                        self.state.status = player.status_line();
                    }
                    self.show_controls();
                    self.resume_pump(window, cx);
                }
                Effect::ReloadPlayer => {
                    if let Some(player) = self.player.as_ref() {
                        player.reload();
                    }
                    self.state.status = "重连中…".into();
                    self.show_controls();
                    self.resume_pump(window, cx);
                }
                Effect::SeekBy(seconds) => {
                    if let Some(player) = self.player.as_ref() {
                        player.seek_by(seconds);
                        self.state.status = player.status_line();
                    }
                    self.show_controls();
                }
                Effect::VolumeBy(delta) => {
                    if let Some(player) = self.player.as_ref() {
                        player.adjust_volume(delta);
                        self.state.status = player.status_line();
                    }
                    self.show_controls();
                }
                Effect::ToggleMute => {
                    if let Some(player) = self.player.as_ref() {
                        player.toggle_mute();
                        self.state.status = player.status_line();
                    }
                    self.show_controls();
                }
                Effect::ToggleDanmaku => {
                    self.dm_on = !self.dm_on;
                    self.state.status = if self.dm_on {
                        "弹幕已开启".into()
                    } else {
                        "弹幕已关闭".into()
                    };
                    self.show_controls();
                }
            }
        }
        cx.notify();
    }

    fn spawn_resolve(&mut self, request_id: u64, rid: String, cx: &mut Context<Self>) {
        self.probe_tasks.clear();
        self.resolve_task = Some(cx.spawn(async move |this, cx| {
            let resolved = cx
                .background_spawn(async move { douyin::resolve(&rid) })
                .await;

            let next = this.update(cx, |view, cx| {
                let next = view.state.on_resolve(request_id, resolved);
                cx.notify();
                next
            });
            let Ok(Some((epoch, urls))) = next else {
                return;
            };

            _ = this.update(cx, |view, cx| {
                view.start_probes(epoch, urls, true, cx);
            });
        }));
    }

    /// 每条直链单独开一个后台任务，探测完一条就更新一条。
    ///
    /// 之前的做法是 `probe_all` 等整批结束再一次性写回，慢线路会把整个
    /// 清晰度页拖到 8s 超时；现在列表会边测边亮，也不阻塞 UI。
    fn start_probes(
        &mut self,
        epoch: u64,
        urls: Vec<String>,
        initial: bool,
        cx: &mut Context<Self>,
    ) {
        self.probe_tasks.clear();
        for (ix, url) in urls.into_iter().enumerate() {
            let task = cx.spawn(async move |this, cx| {
                let probe = cx
                    .background_spawn(async move { douyin::probe(&url) })
                    .await;
                _ = this.update(cx, |view, cx| {
                    if view.state.on_probe(epoch, ix, probe, initial) {
                        cx.notify();
                    }
                });
            });
            self.probe_tasks.push(task);
        }
    }

    fn spawn_probe(&mut self, epoch: u64, urls: Vec<String>, cx: &mut Context<Self>) {
        self.start_probes(epoch, urls, false, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_page(
        &mut self,
        request_id: u64,
        key: String,
        id: &'static str,
        ptype: &'static str,
        offset: usize,
        fresh: bool,
        cx: &mut Context<Self>,
    ) {
        self.discover_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(
                    async move { discover::fetch_page(&key, id, ptype, offset, fresh) },
                )
                .await;
            _ = this.update(cx, |view, cx| {
                view.state.on_page(request_id, result);
                cx.notify();
            });
        }));
    }

    // ---------------------------------------------------------------- 入口包装

    fn start_resolve(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value();
        self.state.set_input(text);
        let mut fx = Vec::new();
        self.state.begin_resolve(&mut fx);
        self.run(fx, window, cx);
    }

    /// 把状态机动作转成副作用并执行。
    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let mut fx = Vec::new();
        self.state.dispatch(action, &mut fx);
        if self.screen == Screen::Player {
            self.show_controls();
        }
        self.run(fx, window, cx);
    }

    // ---------------------------------------------------------------- 播放器覆盖层

    /// 显示顶部 / 底部控制条，并从现在开始计时自动隐藏。
    fn show_controls(&mut self) {
        self.controls_visible = true;
        self.controls_deadline = Some(Instant::now() + CONTROLS_IDLE);
    }

    /// 每帧检查一次：鼠标静止够久、没悬停在控制条上就隐藏覆盖层。
    fn tick_controls(&mut self) {
        if !self.controls_visible || self.top_hovered || self.bottom_hovered {
            return;
        }
        if self.dm_settings_open {
            return;
        }
        if self
            .controls_deadline
            .is_some_and(|at| Instant::now() >= at)
        {
            self.controls_visible = false;
            self.controls_deadline = None;
        }
    }

    /// 单击/双击消歧后的播放暂停切换。
    fn toggle_playback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(player) = self.player.as_ref() {
            player.toggle_pause();
            self.state.status = player.status_line();
        }
        self.show_controls();
        cx.notify();
        self.resume_pump(window, cx);
    }

    /// 视频区域按下鼠标：单击暂停/继续（延迟到双击判定之后），双击全屏。
    fn on_video_press(&mut self, click_count: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.show_controls();
        self.click_epoch = self.click_epoch.wrapping_add(1);
        let epoch = self.click_epoch;

        if click_count >= 2 {
            // 取消还在等待的单击：epoch 已经变了。
            window.toggle_fullscreen();
            self.controls_deadline = Some(Instant::now() + CONTROLS_IDLE);
            cx.notify();
            return;
        }

        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(CLICK_DELAY).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.click_epoch == epoch && this.screen == Screen::Player {
                    this.toggle_playback(window, cx);
                }
            });
        })
        .detach();
    }

    /// 点进度条跳转；直播（没有 duration）直接忽略。
    fn seek_from_pointer(&mut self, x: Pixels, cx: &mut Context<Self>) {
        self.show_controls();
        let Some(player) = self.player.as_ref() else {
            return;
        };
        if player.snapshot().duration <= 1.0 {
            cx.notify();
            return;
        }
        let Some(bounds) = *self.seek_bounds.borrow() else {
            return;
        };
        let width = bounds.size.width.as_f32();
        if width <= 0.0 {
            return;
        }
        let fraction = ((x - bounds.origin.x).as_f32() / width).clamp(0.0, 1.0);
        player.seek_to_fraction(fraction as f64);
        self.state.status = player.status_line();
        cx.notify();
    }

    fn go_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.act(Action::GoHome, window, cx);
    }

    fn open_discover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.act(Action::OpenDiscover, window, cx);
    }

    /// Esc：全屏时先退全屏；播放页回清晰度页；首页退出程序，其它页面回首页。
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.screen == Screen::Player {
            if window.is_fullscreen() {
                window.toggle_fullscreen();
                self.show_controls();
                cx.notify();
                return;
            }
            self.leave_player(window);
            self.screen = Screen::Quality;
            self.error = None;
            self.status = "选一档播放".into();
            cx.notify();
            return;
        }
        if self.screen == Screen::Home && !self.hist_nav {
            cx.quit();
            return;
        }
        self.act(Action::GoHome, window, cx);
    }

    fn move_selection(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let action = if delta < 0 {
            Action::MoveUp
        } else {
            Action::MoveDown
        };
        self.act(action, window, cx);
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.act(Action::Confirm, window, cx);
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.act(Action::Reload, window, cx);
    }

    fn load_more_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.act(Action::LoadMore, window, cx);
    }

    fn sort_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.act(Action::Sort, window, cx);
    }

    fn reprobe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.act(Action::LoadMore, window, cx);
    }

    fn play_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.act(Action::Play, window, cx);
    }

    fn load_category(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        let mut fx = Vec::new();
        self.state.load_category(idx, &mut fx);
        self.run(fx, window, cx);
    }

    fn load_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut fx = Vec::new();
        self.state.load_current(&mut fx);
        self.run(fx, window, cx);
    }

    fn load_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut fx = Vec::new();
        self.state.load_more(&mut fx);
        self.run(fx, window, cx);
    }

    fn change_sub(&mut self, sub: usize, window: &mut Window, cx: &mut Context<Self>) {
        let mut fx = Vec::new();
        self.state.change_sub(sub, &mut fx);
        self.run(fx, window, cx);
    }

    fn toggle_sort(&mut self, cx: &mut Context<Self>) {
        self.state.toggle_sort();
        cx.notify();
    }

    // ---------------------------------------------------------------- 播放（M2 临时：外部 mpv）

    #[allow(clippy::too_many_arguments)]
    fn start_play(
        &mut self,
        url: String,
        title: String,
        rid: String,
        nick: String,
        room_title: String,
        quality: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.error = None;

        let force_external = std::env::var("DY_LIVE_MPV_MODE")
            .map(|value| value.eq_ignore_ascii_case("external"))
            .unwrap_or(false);

        if !force_external {
            match Player::new(url.clone(), title.clone()) {
                Ok(player) => {
                    self.state.record_play(&rid, &nick, &room_title);
                    self.player = Some(player);
                    self.player_frame = None;
                    self.start_chat();
                    self.state.on_play_started(&quality);
                    self.dm_settings_open = false;
                    self.controls_visible = true;
                    self.controls_deadline = Some(Instant::now() + CONTROLS_IDLE);
                    self.top_hovered = false;
                    self.bottom_hovered = false;
                    window.focus(&self.focus_handle, cx);
                    cx.notify();
                    cx.on_next_frame(window, |this, window, cx| this.pump_frames(window, cx));
                    return;
                }
                Err(err) => self.state.on_play_unavailable(&err.to_string()),
            }
        }

        self.play_external(url, title, rid, nick, room_title, cx);
    }

    /// 兜底：起一个系统 mpv 进程（没有 libmpv 或设置 `DY_LIVE_MPV_MODE=external` 时）。
    fn play_external(
        &mut self,
        url: String,
        title: String,
        rid: String,
        nick: String,
        room_title: String,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        cx.notify();

        self.play_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let mut cmd = std::process::Command::new("mpv");
                    cmd.arg("--ytdl=no")
                        .arg(format!("--force-media-title={title}"))
                        .arg(&url);
                    match cmd.spawn() {
                        Ok(mut child) => match child.wait() {
                            Ok(status) => Ok(status.success()),
                            Err(err) => Err(format!("等待 mpv 失败: {err}")),
                        },
                        Err(err) => Err(format!("启动 mpv 失败: {err}")),
                    }
                })
                .await;

            _ = this.update(cx, |view, cx| {
                match result {
                    Ok(ok) => view.state.on_external_exit(ok, &rid, &nick, &room_title),
                    Err(err) => view.error = Some(err),
                }
                cx.notify();
            });
        }));
    }

    /// 内嵌播放时每帧从 mpv 取最新画面；暂停或结束时停止循环。
    fn pump_frames(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (frame, snapshot, status) = match self.player.as_ref() {
            Some(player) => (player.take_frame(), player.snapshot(), player.status_line()),
            None => return,
        };

        self.tick_controls();

        if let Some(frame) = frame {
            // 换帧时把上一帧从纹理图集里删掉，否则每一帧都会留一张纹理，
            // 1080p60 下大约每秒几十 MB。
            if let Some(old) = self.player_frame.replace(frame) {
                let _ = window.drop_image(old);
            }
        }
        self.status = status;

        let playing = !snapshot.pause && !snapshot.ended && snapshot.error.is_none();
        if playing {
            let now = Instant::now();
            let delta = self
                .dm_last_tick
                .map(|last| now.duration_since(last).as_secs_f64() * 1000.0)
                .unwrap_or(0.0);
            self.dm_last_tick = Some(now);
            self.dm_clock_ms += delta.clamp(0.0, 100.0);
        } else {
            self.dm_last_tick = None;
        }

        // 先按当前视频显示尺寸更新轨道，再推入新弹幕，避免用默认 1280 计算速度。
        let (src_w, src_h) = (snapshot.width as f32, snapshot.height as f32);
        if src_w > 0.0 && src_h > 0.0 {
            // 播放页隐藏了顶栏 / 状态栏，视频区域就是整个窗口。
            let viewport = window.viewport_size();
            let avail_w = viewport.width.as_f32().max(120.0);
            let avail_h = viewport.height.as_f32().max(120.0);
            let scale = (avail_w / src_w).min(avail_h / src_h);
            let disp_w = (src_w * scale).max(2.0);
            let disp_h = (src_h * scale).max(2.0);
            self.danmaku.set_viewport(disp_w, disp_h);
            if let Some(player) = self.player.as_ref() {
                // 让 mpv 按实际显示尺寸渲染，而不是回读整张 1080p。
                player.set_display_size(disp_w, disp_h);
            }
            let text_style = dm_text(cx, self.danmaku_config.font_size);
            self.drain_chat(window, &text_style);
        }
        self.danmaku.advance(self.dm_clock_ms);
        cx.notify();

        if playing {
            cx.on_next_frame(window, |this, window, cx| this.pump_frames(window, cx));
        }
    }

    fn resume_pump(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(player) = self.player.as_ref() {
            if player.is_running() && !player.snapshot().pause {
                cx.on_next_frame(window, |this, window, cx| this.pump_frames(window, cx));
            }
        }
    }

    fn leave_player(&mut self, window: &mut Window) {
        self.stop_chat();
        self.player = None;
        if let Some(frame) = self.player_frame.take() {
            let _ = window.drop_image(frame);
        }
        self.danmaku = Engine::new(self.danmaku_config.clone());
        self.dm_clock_ms = 0.0;
        self.dm_last_tick = None;
        self.dm_seq = 0;
        self.online = None;
        self.dm_status.clear();
        self.dm_settings_open = false;
        self.controls_visible = true;
        self.controls_deadline = None;
        self.top_hovered = false;
        self.bottom_hovered = false;
        self.click_epoch = self.click_epoch.wrapping_add(1);
        *self.seek_bounds.borrow_mut() = None;
    }

    // ---------------------------------------------------------------- 弹幕

    /// 为当前房间启动弹幕 WebSocket。房间信息来自状态机里的 `room`。
    fn start_chat(&mut self) {
        self.stop_chat();
        let Some(room) = self.state.room.as_ref() else {
            return;
        };
        if room.id_str.is_empty() {
            self.dm_status = "没有 room_id，弹幕不可用".into();
            return;
        }

        let args = live_danmaku::protocol::Args {
            web_rid: room.rid.clone(),
            room_id: room.id_str.clone(),
            user_id: live_danmaku::sign::visitor_id(),
            cookie: room.cookie.clone(),
        };
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("danmaku-ws".into())
            .spawn(move || {
                live_danmaku::ws::run(
                    &args,
                    live_danmaku::protocol::HANDSHAKE_UA,
                    None,
                    &stop_thread,
                    &mut |notice| {
                        let _ = tx.send(notice);
                    },
                );
            })
            .ok();

        self.chat = Some(ChatFeed { rx, stop, thread });
        self.dm_status = "连接弹幕…".into();
    }

    fn stop_chat(&mut self) {
        if let Some(mut feed) = self.chat.take() {
            feed.stop.store(true, Ordering::Relaxed);
            if let Some(thread) = feed.thread.take() {
                // 读超时最多 1 秒，放到后台 join，别卡 UI。
                std::thread::spawn(move || {
                    let _ = thread.join();
                });
            }
        }
    }

    fn drain_chat(&mut self, window: &mut Window, text_style: &DanmakuText) {
        let mut notices = Vec::new();
        if let Some(feed) = self.chat.as_ref() {
            while let Ok(notice) = feed.rx.try_recv() {
                notices.push(notice);
            }
        }
        for notice in notices {
            match notice {
                live_danmaku::ws::Notice::Status(status) => {
                    self.dm_status = chat_status_text(&status);
                }
                live_danmaku::ws::Notice::Events(events) => {
                    for event in events {
                        self.push_chat_event(event, window, text_style);
                    }
                }
            }
        }
    }

    fn push_chat_event(
        &mut self,
        event: live_danmaku::protocol::Event,
        window: &mut Window,
        text_style: &DanmakuText,
    ) {
        match event {
            live_danmaku::protocol::Event::Chat { user, text, id, .. } => {
                if text.trim().is_empty() {
                    return;
                }
                let color = chat_color(&user);
                self.push_danmaku(id, text, color, DanmakuMode::Scroll, window, text_style);
            }
            live_danmaku::protocol::Event::Gift {
                user,
                name,
                count,
                id,
                ..
            } => {
                let text = if count > 1 {
                    format!("{user} 送出 {name} ×{count}")
                } else {
                    format!("{user} 送出 {name}")
                };
                self.push_danmaku(
                    id,
                    text,
                    0xF0C0_40FF,
                    DanmakuMode::Scroll,
                    window,
                    text_style,
                );
            }
            live_danmaku::protocol::Event::Online(value) => self.online = Some(value),
        }
    }

    fn push_danmaku(
        &mut self,
        id: String,
        text: String,
        color: u32,
        mode: DanmakuMode,
        window: &mut Window,
        text_style: &DanmakuText,
    ) {
        let hsla: Hsla = rgba(color).into();
        let hsla = hsla.opacity(self.danmaku_config.opacity);
        let width = self
            .dm_cache
            .borrow_mut()
            .measure(&text, color, hsla, text_style, window);
        let id = if id.is_empty() {
            self.dm_seq = self.dm_seq.wrapping_add(1);
            format!("local-{}", self.dm_seq)
        } else {
            id
        };
        self.danmaku.push(
            DanmakuItem {
                id,
                text,
                color,
                mode,
                width_px: width,
            },
            self.dm_clock_ms,
        );
    }

    fn recreate_danmaku(&mut self) {
        self.danmaku = Engine::new(self.danmaku_config.clone());
        self.dm_clock_ms = 0.0;
    }

    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .items_center()
            .justify_between()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().font_bold().text_xl().child("dy-live"))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("抖音直播"),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("nav-home")
                            .label("首页")
                            .when(self.screen == Screen::Home, |b| b.ghost())
                            .on_click(cx.listener(|this, _, window, cx| this.go_home(window, cx))),
                    )
                    .child(
                        Button::new("nav-discover")
                            .label("找直播")
                            .when(self.screen == Screen::Discover, |b| b.ghost())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_discover(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("theme-toggle")
                            .small()
                            .label(if cx.theme().mode.is_dark() {
                                "浅色"
                            } else {
                                "暗色"
                            })
                            .on_click(cx.listener(|_, _, window, cx| {
                                let next = if cx.theme().mode.is_dark() {
                                    ThemeMode::Light
                                } else {
                                    ThemeMode::Dark
                                };
                                Theme::change(next, Some(window), cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_status(&self, cx: &mut Context<Self>) -> AnyElement {
        let error = self.error.clone();
        h_flex()
            .items_center()
            .justify_between()
            .px_4()
            .py_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(div().flex_1().truncate().child(self.status.clone()))
            .when_some(error, |row, err| {
                row.child(div().text_color(cx.theme().danger).child(err))
            })
            .into_any_element()
    }

    fn render_home(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let snap = self.state.page();
        let history = snap.history();
        let history_count = history.len();
        let hist_nav = self.hist_nav;
        let hist_sel = self.hist_sel;
        let hist_marked = self.hist_marked.clone();
        let history_rows = history.into_iter().map(|entry| {
            let ix = entry.ix;
            let rid = entry.rid.clone();
            let rid_for_click = rid.clone();
            let rid_for_input = rid.clone();
            let marked = hist_marked.contains(&rid);
            h_flex()
                .id(("history", ix))
                .items_center()
                .gap_3()
                .px_3()
                .py_2()
                .rounded_md()
                .cursor_pointer()
                .when(hist_sel == Some(ix), |row| {
                    row.bg(cx.theme().primary.opacity(0.16))
                })
                .hover(|s| s.bg(cx.theme().accent))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.input.update(cx, |state, cx| {
                        state.set_value(rid_for_input.clone(), window, cx)
                    });
                    this.start_resolve(window, cx);
                }))
                .child(
                    div()
                        .w_6()
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(if marked { "[x]" } else { "[ ]" }),
                )
                .child(div().w_24().flex_shrink_0().font_medium().truncate().child(
                    if entry.nick.is_empty() {
                        rid_for_click.clone()
                    } else {
                        entry.nick.clone()
                    },
                ))
                .child(
                    div()
                        .w_32()
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(rid.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(entry.title.clone()),
                )
                .child(
                    Button::new(("hist-del", ix))
                        .ghost()
                        .xsmall()
                        .label("删除")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            // 删除按钮长在整行的 on_click 里，GPUI 的 click 会冒泡到父级；
                            // 不拦住的话删除后会继续触发行的「打开并解析」。
                            cx.stop_propagation();
                            this.history.remove(&rid);
                            cx.notify();
                        })),
                )
        });

        v_flex()
            .flex_1()
            .min_h_0()
            .p_6()
            .gap_4()
            .child(
                v_flex()
                    .gap_2()
                    .child(div().text_2xl().font_bold().child("打开直播间"))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("支持房间号或 live.douyin.com 链接，回车开始解析"),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.input)))
                    .child(Button::new("resolve").primary().label("解析").on_click(
                        cx.listener(|this, _, window, cx| this.start_resolve(window, cx)),
                    ))
                    .child(Button::new("goto-discover").label("找直播").on_click(
                        cx.listener(|this, _, window, cx| this.open_discover(window, cx)),
                    )),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .gap_2()
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .child(div().font_medium().child("最近观看"))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!("{history_count} 条")),
                            ),
                    )
                    .child(div().text_sm().text_color(cx.theme().muted_foreground).child(
                        if hist_nav {
                            "历史导航：j/k 或 ↑/↓ 移动 · g/G 首尾 · x/Space 标记 · V 全选 · d 删除 · Enter 打开 · Esc 返回输入"
                        } else if history_count == 0 {
                            "播放成功后自动记录，↑/↓ 可进入历史导航"
                        } else {
                            "↑/↓ 或 j/k 进入历史导航（vim）"
                        },
                    ))
                    .child(
                        v_flex()
                            .id("history-list")
                            .flex_1()
                            .min_h_0()
                            .gap_1()
                            .overflow_y_scroll()
                            .when(history_count == 0, |list| {
                                list.child(
                                    div()
                                        .text_sm()
                                        .text_color(cx.theme().muted_foreground)
                                        .py_4()
                                        .child("还没有历史记录，播放成功后会出现在这里"),
                                )
                            })
                            .children(history_rows),
                    ),
            )
            .into_any_element()
    }

    fn render_loading(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .flex_1()
            .items_center()
            .justify_center()
            .gap_3()
            .child(div().text_xl().child("解析中…"))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.status.clone()),
            )
            .into_any_element()
    }

    fn render_quality(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let snap = self.state.page();
        let Some(room) = snap.room().cloned() else {
            return self.render_loading(cx);
        };
        let probing = snap.probing();

        let rows = snap.quality_rows().into_iter().map(|row| {
            let ix = row.ix;
            h_flex()
                .id(("quality", ix))
                .items_center()
                .gap_3()
                .px_4()
                .py_2()
                .cursor_pointer()
                .when(row.selected, |r| r.bg(cx.theme().primary.opacity(0.16)))
                .hover(|s| s.bg(cx.theme().accent))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.sel = ix;
                    cx.notify();
                }))
                .child(
                    div()
                        .w_24()
                        .flex_shrink_0()
                        .font_medium()
                        .child(row.quality),
                )
                .child(div().w_32().flex_shrink_0().child(row.res))
                .child(
                    div()
                        .w_16()
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(row.proto),
                )
                .child(
                    div()
                        .w_20()
                        .flex_shrink_0()
                        .text_sm()
                        .when(row.ok, |d| d.text_color(cx.theme().primary))
                        .child(row.conn),
                )
                .child(
                    div()
                        .w_20()
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(row.latency),
                )
        });

        v_flex()
            .flex_1()
            .min_h_0()
            .p_6()
            .gap_4()
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_2xl().font_bold().child(room.nick.clone()))
                    .child(div().child(room.title.clone()))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "房间号 {} · 在线 {} · status={}",
                                room.rid, room.online, room.status
                            )),
                    ),
            )
            .child(
                v_flex()
                    .border_1()
                    .rounded_lg()
                    .border_color(cx.theme().border)
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_3()
                            .px_4()
                            .py_2()
                            .bg(cx.theme().muted)
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(div().w_24().flex_shrink_0().child("档位"))
                            .child(div().w_32().flex_shrink_0().child("分辨率"))
                            .child(div().w_16().flex_shrink_0().child("协议"))
                            .child(div().w_20().flex_shrink_0().child("连通"))
                            .child(div().w_20().flex_shrink_0().child("延迟")),
                    )
                    .children(rows),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("play")
                            .primary()
                            .label(if probing {
                                "播放（还在测速）"
                            } else {
                                "播放"
                            })
                            .on_click(
                                cx.listener(|this, _, window, cx| this.play_selected(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("reprobe")
                            .label("重新测速")
                            .on_click(cx.listener(|this, _, window, cx| this.reprobe(window, cx))),
                    )
                    .child(Button::new("reparse").label("重新解析").on_click(
                        cx.listener(|this, _, window, cx| this.start_resolve(window, cx)),
                    ))
                    .child(
                        Button::new("quality-back")
                            .label("返回")
                            .on_click(cx.listener(|this, _, window, cx| this.go_home(window, cx))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("j/k 选择 · g/G 首尾 · Enter 播放 · f 强制 · p 重测 · r 重解析 · Esc 返回"),
                    ),
            )
            .into_any_element()
    }

    fn render_player(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (snapshot, title) = match self.player.as_ref() {
            Some(player) => (player.snapshot(), player.title.clone()),
            None => return self.render_loading(cx),
        };
        let frame = self.player_frame.clone();
        let paused = snapshot.pause;
        let ended = snapshot.ended || snapshot.error.is_some();
        let volume = snapshot.volume;
        let duration = snapshot.duration;
        let time_pos = snapshot.time_pos;

        // 播放页隐藏了顶栏 / 状态栏，视频就是整个窗口，控制条浮在画面上。
        let viewport = window.viewport_size();
        let avail_w = viewport.width.as_f32().max(120.0);
        let avail_h = viewport.height.as_f32().max(120.0);

        let (src_w, src_h) = (snapshot.width as f32, snapshot.height as f32);
        let (disp_w, disp_h) = if src_w > 0.0 && src_h > 0.0 {
            let scale = (avail_w / src_w).min(avail_h / src_h);
            (src_w * scale, src_h * scale)
        } else {
            (avail_w, avail_h)
        };
        self.danmaku.set_viewport(disp_w, disp_h);
        if let Some(player) = self.player.as_ref() {
            player.set_display_size(disp_w, disp_h);
        }
        let visible = if self.dm_on {
            self.danmaku.visible()
        } else {
            Vec::new()
        };

        let video: AnyElement = match frame {
            Some(frame) => {
                let cache = self.dm_cache.clone();
                let text_style = dm_text(cx, self.danmaku_config.font_size);
                let lane_height = px(self.danmaku_config.lane_height());
                let overlay = canvas(
                    move |_bounds, _window, _cx| (),
                    move |bounds, _state, window, cx| {
                        paint_items(
                            &visible,
                            &cache,
                            bounds,
                            &text_style,
                            lane_height,
                            window,
                            cx,
                        );
                    },
                );
                div()
                    .relative()
                    .w(px(disp_w))
                    .h(px(disp_h))
                    .overflow_hidden()
                    .child(img(frame).size_full().object_fit(ObjectFit::Fill))
                    .child(
                        overlay
                            .absolute()
                            .top_0()
                            .left_0()
                            .w(px(disp_w))
                            .h(px(disp_h)),
                    )
                    .into_any_element()
            }
            None => v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .text_color(cx.theme().muted_foreground)
                .child(if ended {
                    "播放结束"
                } else {
                    "等待画面…"
                })
                .into_any_element(),
        };

        let dm_font = self.danmaku_config.font_size;
        let dm_area = self.danmaku_config.area_ratio;
        let dm_opacity = self.danmaku_config.opacity;
        let dm_seconds = self.danmaku_config.duration_ms / 1000;
        let dm_low = self.danmaku_config.max_per_sec <= 24;

        let quality_buttons = self.cands.iter().enumerate().map(|(ix, cand)| {
            let url = cand.url.clone();
            let name = cand.display_name();
            Button::new(("quality-switch", ix))
                .small()
                .label(cand.display_name())
                .when(ix == self.sel, |button| button.primary())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.sel = ix;
                    if let Some(player) = this.player.as_mut() {
                        player.switch_url(url.clone());
                    }
                    this.status = format!("切换清晰度：{name}");
                    this.show_controls();
                    cx.notify();
                    this.resume_pump(window, cx);
                }))
        });

        let online_text = self
            .online
            .map(|count| format!("在线 {count}"))
            .unwrap_or_else(|| "在线 —".into());
        let quality_label = self
            .cands
            .get(self.sel)
            .map(|cand| format!("画质 · {}", cand.display_name()))
            .unwrap_or_else(|| "画质".into());
        let live = !(duration.is_finite() && duration > 1.0);
        let progress = if live {
            1.0
        } else {
            (time_pos / duration).clamp(0.0, 1.0) as f32
        };
        let time_label = if live {
            "直播".to_string()
        } else {
            format!("{} / {}", fmt_time(time_pos), fmt_time(duration))
        };
        let dm_state = if self.dm_on {
            self.dm_status.clone()
        } else {
            "弹幕已关".into()
        };
        let info_line = format!("{} · {online_text} · {dm_state}", self.status);
        let chrome = self.controls_visible || self.dm_settings_open;

        // 视频画面：铺满窗口、按比例居中；点击 / 双击交给 stage 处理。
        let stage = div()
            .id("player-stage")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    if this.screen == Screen::Player {
                        this.on_video_press(event.click_count, window, cx);
                    }
                }),
            )
            .child(video);

        // 顶部：标题 + 在线 / 弹幕状态。悬停时保持可见。
        let top = div()
            .id("player-top")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .flex()
            .items_start()
            .justify_between()
            .gap_4()
            .px_6()
            .pt_3()
            .pb_12()
            .bg(linear_gradient(
                180.,
                linear_color_stop(rgba(0x000000CC), 0.),
                linear_color_stop(rgba(0x00000000), 1.),
            ))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.top_hovered = *hovered;
                if *hovered {
                    this.show_controls();
                }
                cx.notify();
            }))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .text_color(gpui_kit::white())
                    .child(div().text_lg().font_medium().truncate().child(title))
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgba(0xFFFFFFB8))
                            .truncate()
                            .child(info_line),
                    ),
            )
            .child(
                chrome_button("player-back", "返回", cx).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.leave_player(window);
                        this.screen = Screen::Quality;
                        this.status = "选一档播放".into();
                        cx.notify();
                    },
                )),
            );

        // 进度条：直播满格红色；点播可点击跳转。
        let seek_slot = self.seek_bounds.clone();
        let track = div()
            .id("player-seek")
            .relative()
            .h(px(14.))
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.seek_from_pointer(event.position.x, cx);
                }),
            )
            .child(
                div()
                    .relative()
                    .h(px(4.))
                    .w_full()
                    .rounded_md()
                    .bg(rgba(0xFFFFFF33))
                    .child(
                        div()
                            .h_full()
                            .w(relative(progress))
                            .rounded_md()
                            .bg(if live {
                                rgba(0xFF2D55FF).into()
                            } else {
                                gpui_kit::white()
                            }),
                    )
                    .child(canvas(
                        move |bounds, _window, _cx| {
                            *seek_slot.borrow_mut() = Some(bounds);
                        },
                        |_bounds, _state, _window, _cx| (),
                    )),
            );

        // 底部控制条
        let controls = div()
            .id("player-bottom")
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .px_6()
            .pt_12()
            .pb_3()
            .bg(linear_gradient(
                0.,
                linear_color_stop(rgba(0x00000000), 0.),
                linear_color_stop(rgba(0x000000CC), 1.),
            ))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.bottom_hovered = *hovered;
                if *hovered {
                    this.show_controls();
                }
                cx.notify();
            }))
            .child(
                h_flex().items_center().gap_2().child(track).child(
                    div()
                        .text_sm()
                        .text_color(gpui_kit::white())
                        .child(time_label),
                ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .pt_2()
                    .child(
                        chrome_button("player-pause", if paused { "继续" } else { "暂停" }, cx)
                            .on_click(cx.listener(|this, _, window, cx| {
                                if let Some(player) = this.player.as_ref() {
                                    player.toggle_pause();
                                    this.status = player.status_line();
                                }
                                this.show_controls();
                                cx.notify();
                                this.resume_pump(window, cx);
                            })),
                    )
                    .child(
                        chrome_button("player-back-10", "−10s", cx).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Some(player) = this.player.as_ref() {
                                    player.seek_by(-10.0);
                                }
                                this.show_controls();
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        chrome_button("player-fwd-10", "+10s", cx).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Some(player) = this.player.as_ref() {
                                    player.seek_by(10.0);
                                }
                                this.show_controls();
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        chrome_button(
                            "player-mute",
                            if snapshot.mute {
                                "取消静音"
                            } else {
                                "静音"
                            },
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(player) = this.player.as_ref() {
                                player.toggle_mute();
                                this.status = player.status_line();
                            }
                            this.show_controls();
                            cx.notify();
                        })),
                    )
                    .child(
                        chrome_button("player-vol-down", "音量-", cx).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Some(player) = this.player.as_ref() {
                                    player.adjust_volume(-5.0);
                                    this.status = player.status_line();
                                }
                                this.show_controls();
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        div()
                            .w(px(72.))
                            .text_center()
                            .text_sm()
                            .text_color(gpui_kit::white())
                            .child(format!("音量 {volume:.0}")),
                    )
                    .child(
                        chrome_button("player-vol-up", "音量+", cx).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Some(player) = this.player.as_ref() {
                                    player.adjust_volume(5.0);
                                    this.status = player.status_line();
                                }
                                this.show_controls();
                                cx.notify();
                            },
                        )),
                    )
                    .child(div().flex_1())
                    .child(chrome_button("player-quality", quality_label, cx).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.dm_settings_open = !this.dm_settings_open;
                            this.show_controls();
                            cx.notify();
                        }),
                    ))
                    .child(
                        chrome_button(
                            "player-dm",
                            if self.dm_on {
                                "弹幕 开"
                            } else {
                                "弹幕 关"
                            },
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.dm_on = !this.dm_on;
                            this.show_controls();
                            cx.notify();
                        })),
                    )
                    .child(
                        chrome_button("player-settings", "设置", cx).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.dm_settings_open = !this.dm_settings_open;
                                this.show_controls();
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        chrome_button("player-reload", "重连", cx).on_click(cx.listener(
                            |this, _, window, cx| {
                                if let Some(player) = this.player.as_ref() {
                                    player.reload();
                                }
                                this.status = "重连中…".into();
                                this.show_controls();
                                cx.notify();
                                this.resume_pump(window, cx);
                            },
                        )),
                    )
                    .child(
                        chrome_button(
                            "player-fullscreen",
                            if window.is_fullscreen() {
                                "退出全屏"
                            } else {
                                "全屏"
                            },
                            cx,
                        )
                        .on_click(cx.listener(|_, _, window, _cx| {
                            window.toggle_fullscreen();
                        })),
                    ),
            );

        // 画质 / 弹幕设置面板：浮在控制条上方，不占视频布局。
        let dm_panel = self.dm_settings_open.then(|| {
            v_flex()
                .id("player-settings")
                .absolute()
                .right(px(24.))
                .bottom(px(136.))
                .w(px(480.))
                .max_h(px(540.))
                .overflow_y_scroll()
                .gap_3()
                .p_4()
                .text_sm()
                .bg(cx.theme().popover)
                .text_color(cx.theme().popover_foreground)
                .border_1()
                .border_color(cx.theme().border)
                .rounded_lg()
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .child(div().font_medium().child("清晰度 / 弹幕"))
                        .child(
                            Button::new("player-settings-close")
                                .xsmall()
                                .label("关闭")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.dm_settings_open = false;
                                    cx.notify();
                                })),
                        ),
                )
                .child(h_flex().flex_wrap().gap_1().children(quality_buttons))
                .child(div().h(px(1.)).w_full().bg(cx.theme().border))
                .child(
                    h_flex()
                        .items_center()
                        .gap_1()
                        .child(div().mr_1().child("字号"))
                        .child(
                            Button::new("dm-font-down")
                                .xsmall()
                                .label("−")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.danmaku_config.font_size =
                                        (this.danmaku_config.font_size - 2.0).clamp(14.0, 30.0);
                                    this.recreate_danmaku();
                                    cx.notify();
                                })),
                        )
                        .child(div().w_6().text_center().child(format!("{dm_font:.0}")))
                        .child(
                            Button::new("dm-font-up")
                                .xsmall()
                                .label("+")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.danmaku_config.font_size =
                                        (this.danmaku_config.font_size + 2.0).clamp(14.0, 30.0);
                                    this.recreate_danmaku();
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("dm-area")
                                .xsmall()
                                .label(format!("区域 {:.0}%", dm_area * 100.0))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.danmaku_config.area_ratio =
                                        match (this.danmaku_config.area_ratio * 100.0) as u32 {
                                            25 => 0.5,
                                            50 => 0.75,
                                            75 => 1.0,
                                            _ => 0.25,
                                        };
                                    this.danmaku.set_config(this.danmaku_config.clone());
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("dm-opacity-down")
                                .xsmall()
                                .label("透明-")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.danmaku_config.opacity =
                                        (this.danmaku_config.opacity - 0.1).clamp(0.2, 1.0);
                                    this.danmaku.set_config(this.danmaku_config.clone());
                                    this.dm_cache.borrow_mut().clear();
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .w_10()
                                .text_center()
                                .child(format!("{:.0}%", dm_opacity * 100.0)),
                        )
                        .child(
                            Button::new("dm-opacity-up")
                                .xsmall()
                                .label("透明+")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.danmaku_config.opacity =
                                        (this.danmaku_config.opacity + 0.1).clamp(0.2, 1.0);
                                    this.danmaku.set_config(this.danmaku_config.clone());
                                    this.dm_cache.borrow_mut().clear();
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_1()
                        .child(div().mr_1().child("时长"))
                        .child(
                            Button::new("dm-duration-down")
                                .xsmall()
                                .label("−")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.danmaku_config.duration_ms = this
                                        .danmaku_config
                                        .duration_ms
                                        .saturating_sub(1000)
                                        .max(5_000);
                                    this.danmaku.set_config(this.danmaku_config.clone());
                                    cx.notify();
                                })),
                        )
                        .child(div().w_8().text_center().child(format!("{dm_seconds}s")))
                        .child(
                            Button::new("dm-duration-up")
                                .xsmall()
                                .label("+")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.danmaku_config.duration_ms =
                                        (this.danmaku_config.duration_ms + 1000).min(20_000);
                                    this.danmaku.set_config(this.danmaku_config.clone());
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("dm-low-perf")
                                .xsmall()
                                .label(if dm_low { "低配 开" } else { "低配 关" })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if this.danmaku_config.max_per_sec <= 24 {
                                        this.danmaku_config.max_per_sec = 60;
                                        this.danmaku_config.max_lanes = 0;
                                    } else {
                                        this.danmaku_config.max_per_sec = 24;
                                        this.danmaku_config.max_lanes = 12;
                                    }
                                    this.danmaku.set_config(this.danmaku_config.clone());
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child("Space/K 暂停 · J/L ±10s · ←/→ ±5s · ↑/↓ 音量 · M 静音 · C 弹幕 · F 全屏 · Esc 返回"),
                )
                .into_any_element()
        });

        let mut layers: Vec<AnyElement> = Vec::new();
        if chrome {
            layers.push(top.into_any_element());
            layers.push(controls.into_any_element());
        }
        if let Some(panel) = dm_panel {
            layers.push(panel);
        }

        div()
            .id("player-root")
            .flex_1()
            .min_h_0()
            .relative()
            .overflow_hidden()
            .bg(gpui_kit::black())
            .on_mouse_move(cx.listener(|this, _event: &MouseMoveEvent, _, cx| {
                if this.screen != Screen::Player {
                    return;
                }
                if this.controls_visible {
                    this.controls_deadline = Some(Instant::now() + CONTROLS_IDLE);
                } else {
                    this.show_controls();
                    cx.notify();
                }
            }))
            .child(stage)
            .children(layers)
            .into_any_element()
    }

    fn render_discover(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let snap = self.state.page();

        let cats = snap.categories().into_iter().map(|tab| {
            let ix = tab.ix;
            Button::new(("cat", ix))
                .label(tab.name)
                .when(tab.selected, |b| b.primary())
                .on_click(
                    cx.listener(move |this, _, window, cx| this.load_category(ix, window, cx)),
                )
        });

        let subs = snap.game_subs().map(|tabs| {
            let items: Vec<AnyElement> =
                tabs.into_iter()
                    .map(|tab| {
                        let idx = tab.ix;
                        Button::new(("sub", idx))
                            .label(tab.name)
                            .when(tab.selected, |b| b.primary())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.change_sub(idx, window, cx)
                            }))
                            .into_any_element()
                    })
                    .collect();
            h_flex()
                .id("sub-tabs")
                .gap_1()
                .px_4()
                .pb_2()
                .overflow_x_scroll()
                .children(items)
                .into_any_element()
        });

        let rooms = snap.discover_rows().into_iter().map(|row| {
            let ix = row.ix;
            let rid = row.rid.clone();
            h_flex()
                .id(("room", ix))
                .items_center()
                .gap_3()
                .px_4()
                .py_2()
                .cursor_pointer()
                .when(row.selected, |r| r.bg(cx.theme().primary.opacity(0.16)))
                .hover(|s| s.bg(cx.theme().accent))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.input
                        .update(cx, |state, cx| state.set_value(rid.clone(), window, cx));
                    this.start_resolve(window, cx);
                }))
                .child(
                    div()
                        .w_8()
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("{}", ix + 1)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(div().font_medium().truncate().child(row.nick))
                        .child(
                            div()
                                .text_sm()
                                .truncate()
                                .text_color(cx.theme().muted_foreground)
                                .child(row.title),
                        ),
                )
                .child(
                    div()
                        .w_24()
                        .flex_shrink_0()
                        .text_right()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(row.online),
                )
                .into_any_element()
        });

        let label = snap.discover_label();
        let count = snap.discover_count_label();
        let sort_label = snap.sort_label();

        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                h_flex()
                    .id("cat-tabs")
                    .gap_1()
                    .px_4()
                    .py_3()
                    .overflow_x_scroll()
                    .children(cats),
            )
            .children(subs)
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .items_center()
                            .gap_3()
                            .child(div().font_medium().child(label))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(count.clone()),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("sort")
                                    .small()
                                    .label(sort_label.clone())
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_sort(cx))),
                            )
                            .child(Button::new("reload").small().label("刷新").on_click(
                                cx.listener(|this, _, window, cx| this.load_current(window, cx)),
                            ))
                            .child(Button::new("more").small().label("下一批").on_click(
                                cx.listener(|this, _, window, cx| this.load_more(window, cx)),
                            )),
                    ),
            )
            .child(
                div()
                    .px_4()
                    .pb_2()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("h/l 或 ←/→ 分区 · [ ] 子分区 · j/k 选择 · g/G 首尾 · s 排序 · r 下一批 · R 刷新 · Enter 打开 · Esc 返回"),
            )
            .child(
                v_flex()
                    .id("room-list")
                    .flex_1()
                    .min_h_0()
                    .gap_1()
                    .p_2()
                    .overflow_y_scroll()
                    .when_some(self.disc.err.clone(), |list, err| {
                        list.child(div().text_color(cx.theme().danger).child(err))
                    })
                    .when(self.disc.rooms.is_empty() && !self.disc.loading, |list| {
                        list.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .p_4()
                                .child("这个分区暂时没有拉到房间"),
                        )
                    })
                    .children(rooms),
            )
            .into_any_element()
    }
}

impl Render for DyLive {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focused_once {
            self.focused_once = true;
            window.focus(&self.focus_handle, cx);
        }

        let body = match self.screen {
            Screen::Home => self.render_home(cx),
            Screen::Loading => self.render_loading(cx),
            Screen::Quality => self.render_quality(cx),
            Screen::Discover => self.render_discover(cx),
            Screen::Player => self.render_player(window, cx),
        };

        v_flex()
            .size_full()
            .track_focus(&self.focus_handle)
            .key_context(match self.screen {
                Screen::Home if self.hist_nav => "DyLive History",
                Screen::Home => "DyLive",
                Screen::Loading => "DyLive Page",
                Screen::Quality => "DyLive Page Quality",
                Screen::Discover => "DyLive Page Discover",
                Screen::Player => "DyLive Page Player",
            })
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                // 历史导航模式下，非 vim 命令的普通字符回到输入框继续输入，
                // 和 TUI 的「按别的键就退出导航」一致。
                if !this.hist_nav {
                    return;
                }
                let ks = &event.keystroke;
                if ks.modifiers.control || ks.modifiers.alt || ks.modifiers.platform {
                    return;
                }
                // 退格不是 vim 命令：退出导航、把焦点还给输入框（和 TUI 一致）。
                if ks.key == "backspace" {
                    this.hist_nav = false;
                    this.hist_marked.clear();
                    this.input.update(cx, |input, cx| input.focus(window, cx));
                    cx.notify();
                    return;
                }
                let Some(text) = ks
                    .key_char
                    .clone()
                    .or_else(|| (ks.key.chars().count() == 1).then(|| ks.key.clone()))
                else {
                    return;
                };
                let mut next = this.state.input.clone();
                next.push_str(&text);
                this.state.set_input(next.clone());
                this.hist_nav = false;
                this.hist_marked.clear();
                this.input.update(cx, |input, cx| {
                    input.set_value(next.clone(), window, cx);
                    input.focus(window, cx);
                });
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &EscapeAction, window, cx| this.escape(window, cx)))
            .on_action(cx.listener(|this, _: &GoHomeAction, window, cx| this.go_home(window, cx)))
            .on_action(cx.listener(|this, _: &OpenDiscoverAction, window, cx| {
                this.open_discover(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &MoveUpAction, window, cx| {
                    this.move_selection(-1, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &MoveDownAction, window, cx| {
                this.move_selection(1, window, cx)
            }))
            .on_action(cx.listener(|this, _: &MoveFirstAction, window, cx| {
                this.act(Action::MoveFirst, window, cx)
            }))
            .on_action(cx.listener(|this, _: &MoveLastAction, window, cx| {
                this.act(Action::MoveLast, window, cx)
            }))
            .on_action(cx.listener(|this, _: &PrevCategoryAction, window, cx| {
                this.act(Action::PrevCategory, window, cx)
            }))
            .on_action(cx.listener(|this, _: &NextCategoryAction, window, cx| {
                this.act(Action::NextCategory, window, cx)
            }))
            .on_action(cx.listener(|this, _: &PrevSubAction, window, cx| {
                this.act(Action::PrevSub, window, cx)
            }))
            .on_action(cx.listener(|this, _: &NextSubAction, window, cx| {
                this.act(Action::NextSub, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ConfirmAction, window, cx| this.confirm(window, cx)))
            .on_action(cx.listener(|this, _: &ReloadAction, window, cx| this.reload(window, cx)))
            .on_action(
                cx.listener(|this, _: &LoadMoreAction, window, cx| {
                    this.load_more_action(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &SortAction, window, cx| this.sort_action(window, cx)))
            .on_action(
                cx.listener(|this, _: &PlayAction, window, cx| this.play_selected(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ForcePlayAction, window, cx| {
                this.act(Action::ForcePlay, window, cx)
            }))
            .on_action(cx.listener(|this, _: &HistoryExitAction, window, cx| {
                this.act(Action::HistoryExit, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &HistoryToggleMarkAction, window, cx| {
                    this.act(Action::HistoryToggleMark, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &HistoryMarkAllAction, window, cx| {
                this.act(Action::HistoryMarkAll, window, cx)
            }))
            .on_action(cx.listener(|this, _: &HistoryDeleteAction, window, cx| {
                this.act(Action::HistoryDelete, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FullscreenAction, window, cx| {
                window.toggle_fullscreen();
                this.show_controls();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &DanmakuSettingsAction, _, cx| {
                if this.screen == Screen::Player {
                    this.dm_settings_open = !this.dm_settings_open;
                    this.show_controls();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &SeekBackAction, window, cx| {
                this.act(Action::SeekBack, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SeekForwardAction, window, cx| {
                this.act(Action::SeekForward, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SeekBackSmallAction, window, cx| {
                this.act(Action::SeekBackSmall, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SeekForwardSmallAction, window, cx| {
                this.act(Action::SeekForwardSmall, window, cx)
            }))
            .on_action(cx.listener(|this, _: &VolumeUpAction, window, cx| {
                this.act(Action::VolumeUp, window, cx)
            }))
            .on_action(cx.listener(|this, _: &VolumeDownAction, window, cx| {
                this.act(Action::VolumeDown, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &MuteAction, window, cx| this.act(Action::Mute, window, cx)),
            )
            .on_action(cx.listener(|this, _: &DanmakuToggleAction, window, cx| {
                this.act(Action::ToggleDanmaku, window, cx)
            }))
            .when(self.screen != Screen::Player, |this| {
                this.child(self.render_header(cx))
            })
            .child(body)
            .when(self.screen != Screen::Player, |this| {
                this.child(self.render_status(cx))
            })
    }
}

/// 让未使用的 `history` 模块路径保持显式引用，避免 clippy 误报。
#[allow(dead_code)]
fn _cache_dir() -> std::path::PathBuf {
    history::cache_dir()
}
