//! GUI 的纯状态机：页面路由、解析/找直播的状态跳转。
//!
//! 这里不 import 任何 GPUI 类型，所以可以在 `tests/` 里直接当作用户可操作的
//! 界面模型来驱动：输入 → [`AppState::begin_resolve`] → 注入后台结果 →
//! 断言 [`AppState::page`] 的画面模型。
//!
//! `DyLive` 只做两件事：
//! 1. 把 UI 事件翻译成 [`Action`] / 文本提交；
//! 2. 执行状态机吐出的 [`Effect`]（spawn 任务、开播放器、更新输入框）。

use std::collections::{HashMap, HashSet};

use dy_live_core::discover::{self, Page, RoomCard};
use dy_live_core::douyin::{self, Candidate, Probe, Room};
use dy_live_core::history::{Entry, History};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Home,
    Loading,
    Quality,
    Discover,
    Player,
}

impl Screen {
    pub fn name(self) -> &'static str {
        match self {
            Screen::Home => "Home",
            Screen::Loading => "Loading",
            Screen::Quality => "Quality",
            Screen::Discover => "Discover",
            Screen::Player => "Player",
        }
    }
}

/// 键盘动作（对应 `main.rs` 里的 KeyBinding）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    GoHome,
    OpenDiscover,
    MoveUp,
    MoveDown,
    Confirm,
    Reload,
    LoadMore,
    Sort,
    Play,
}

/// 状态机要求视图层执行的副作用。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// 取消正在跑的解析任务（视图层 drop `Task`）
    CancelResolve,
    /// 取消正在跑的找直播请求
    CancelDiscover,
    /// 解析直播间
    Resolve {
        request_id: u64,
        rid: String,
    },
    /// 重新测直链连通
    Reprobe {
        epoch: u64,
        urls: Vec<String>,
    },
    /// 拉「找直播」的一页
    FetchPage {
        request_id: u64,
        key: String,
        id: &'static str,
        ptype: &'static str,
        offset: usize,
        append: bool,
        fresh: bool,
    },
    /// 开始播放（视图层决定内嵌还是外部 mpv）
    Play {
        url: String,
        title: String,
        rid: String,
        nick: String,
        room_title: String,
        quality: String,
    },
    TogglePause,
    ReloadPlayer,
    LeavePlayer,
    /// 把房间号写进输入框
    SetInput(String),
    FocusInput,
    FocusRoot,
}

/// 找直播页状态（对齐 TUI 的 `app::Discover`）。
#[derive(Default, Debug, Clone)]
pub struct DiscoverState {
    pub sel: usize,
    /// 游戏子分区下标：0=综合，1..=GAME_SUBS.len()
    pub sub: usize,
    pub rooms: Vec<RoomCard>,
    pub cursor: Option<usize>,
    pub loading: bool,
    pub err: Option<String>,
    /// 已拉取（或正在拉取）的分区 key，用于丢弃过期响应
    pub loaded_key: Option<String>,
    pub offset: usize,
    pub exhausted: bool,
    pub fallback: bool,
    pub sort_asc: bool,
    /// 本会话里每个分区已经展示过的房间号（只在内存里）
    pub seen: HashMap<String, HashSet<String>>,
    pub request_id: u64,
    /// 当前在途请求的语义（回包时用来决定追加还是覆盖）
    pending_append: bool,
    pending_fresh: bool,
}

pub struct AppState {
    pub screen: Screen,
    /// 输入框内容的影子副本：纯逻辑层判断「解析什么」时不必碰 GPUI
    pub input: String,
    pub history: History,
    pub room: Option<Room>,
    pub cands: Vec<Candidate>,
    pub sel: usize,
    pub disc: DiscoverState,
    pub status: String,
    pub error: Option<String>,
    /// 每次解析递增；旧任务的结果回来时直接丢弃
    resolve_id: u64,
    /// 每次测速递增；用于丢弃过期的探测结果
    probe_epoch: u64,
}

impl AppState {
    pub fn new(history: History) -> Self {
        Self {
            screen: Screen::Home,
            input: String::new(),
            history,
            room: None,
            cands: Vec::new(),
            sel: 0,
            disc: DiscoverState::default(),
            status: "输入房间号，或去「找直播」挑一个".into(),
            error: None,
            resolve_id: 0,
            probe_epoch: 0,
        }
    }

    pub fn set_input(&mut self, text: impl Into<String>) {
        self.input = text.into();
    }

    /// 输入框按回车 / 点「解析」。
    pub fn begin_resolve(&mut self, fx: &mut Vec<Effect>) {
        fx.push(Effect::LeavePlayer);
        fx.push(Effect::FocusRoot);
        self.cancel_discover(fx);
        let Some(rid) = douyin::normalize_rid(&self.input) else {
            self.error = Some(
                "房间号或链接不对（例：456497901213 或 https://live.douyin.com/456497901213）"
                    .into(),
            );
            self.screen = Screen::Home;
            self.cancel_resolve(fx);
            return;
        };

        self.error = None;
        self.room = None;
        self.cands.clear();
        self.sel = 0;
        self.screen = Screen::Loading;
        self.status = format!("解析直播间 {rid} …");
        self.resolve_id = self.resolve_id.wrapping_add(1);
        fx.push(Effect::Resolve {
            request_id: self.resolve_id,
            rid,
        });
    }

    pub fn dispatch(&mut self, action: Action, fx: &mut Vec<Effect>) {
        match action {
            Action::GoHome => self.go_home(fx),
            Action::OpenDiscover => self.open_discover(fx),
            Action::MoveUp => self.move_selection(-1),
            Action::MoveDown => self.move_selection(1),
            Action::Confirm => self.confirm(fx),
            Action::Reload => self.reload(fx),
            Action::LoadMore => self.load_more_action(fx),
            Action::Sort => self.sort_action(),
            Action::Play => {
                if self.screen == Screen::Quality {
                    self.play_selected(fx);
                }
            }
        }
    }

    fn cancel_resolve(&mut self, fx: &mut Vec<Effect>) {
        self.resolve_id = self.resolve_id.wrapping_add(1);
        self.probe_epoch = self.probe_epoch.wrapping_add(1);
        fx.push(Effect::CancelResolve);
    }

    fn cancel_discover(&mut self, fx: &mut Vec<Effect>) {
        if self.screen == Screen::Discover || self.disc.loading {
            self.disc.request_id = self.disc.request_id.wrapping_add(1);
            self.disc.loading = false;
            fx.push(Effect::CancelDiscover);
        }
    }

    fn go_home(&mut self, fx: &mut Vec<Effect>) {
        fx.push(Effect::LeavePlayer);
        self.cancel_resolve(fx);
        self.cancel_discover(fx);
        self.screen = Screen::Home;
        self.error = None;
        fx.push(Effect::FocusInput);
    }

    fn open_discover(&mut self, fx: &mut Vec<Effect>) {
        fx.push(Effect::LeavePlayer);
        self.cancel_resolve(fx);
        self.error = None;
        self.screen = Screen::Discover;
        let (key, ..) = self.current_partition();
        if self.disc.loaded_key.as_deref() != Some(key.as_str()) {
            self.load_current(fx);
        }
        fx.push(Effect::FocusRoot);
    }

    // ---------------------------------------------------------------- 解析

    /// 处理解析结果；返回 `Some((epoch, urls))` 表示需要继续测速。
    pub fn on_resolve(
        &mut self,
        request_id: u64,
        result: Result<(Room, Vec<Candidate>), String>,
    ) -> Option<(u64, Vec<String>)> {
        if request_id != self.resolve_id {
            return None;
        }
        match result {
            Ok((room, cands)) => {
                let urls: Vec<String> = cands.iter().map(|c| c.url.clone()).collect();
                self.room = Some(room);
                self.cands = cands;
                self.sel = 0;
                self.screen = Screen::Quality;
                self.status = "解析完成，正在测连通…".into();
                self.probe_epoch = self.probe_epoch.wrapping_add(1);
                Some((self.probe_epoch, urls))
            }
            Err(err) => {
                self.error = Some(err);
                self.screen = Screen::Home;
                self.status = "解析失败".into();
                None
            }
        }
    }

    /// 解析后的首轮测速结果。
    pub fn on_probes(&mut self, epoch: u64, probes: Vec<Probe>) {
        if epoch != self.probe_epoch {
            return;
        }
        for (cand, probe) in self.cands.iter_mut().zip(probes) {
            cand.probe = probe;
        }
        if self.screen == Screen::Quality {
            self.status = "测速完成，选一档播放".into();
        }
    }

    /// 手动重测的结果。
    pub fn on_reprobed(&mut self, epoch: u64, probes: Vec<Probe>) {
        if epoch != self.probe_epoch {
            return;
        }
        for (cand, probe) in self.cands.iter_mut().zip(probes) {
            cand.probe = probe;
        }
        if self.screen == Screen::Quality {
            self.status = "测速完成".into();
        }
    }

    fn reprobe(&mut self, fx: &mut Vec<Effect>) {
        if self.cands.is_empty() {
            return;
        }
        let urls: Vec<String> = self.cands.iter().map(|c| c.url.clone()).collect();
        self.status = "重新测连通…".into();
        self.probe_epoch = self.probe_epoch.wrapping_add(1);
        fx.push(Effect::Reprobe {
            epoch: self.probe_epoch,
            urls,
        });
    }

    // ---------------------------------------------------------------- 找直播

    pub fn current_partition(&self) -> (String, &'static str, &'static str, String) {
        let cat = discover::CATEGORIES[self.disc.sel];
        if cat.key == "4_103" && self.disc.sub > 0 {
            let sub = discover::GAME_SUBS[self.disc.sub - 1];
            (
                format!("{}:{}", cat.key, sub.id),
                sub.id,
                sub.ptype,
                format!("{} · {}", cat.name, sub.name),
            )
        } else if cat.key == "4_103" {
            (
                cat.key.to_string(),
                cat.id,
                "4",
                format!("{} · 综合", cat.name),
            )
        } else {
            (cat.key.to_string(), cat.id, "4", cat.name.to_string())
        }
    }

    pub fn load_category(&mut self, idx: usize, fx: &mut Vec<Effect>) {
        let idx = idx.min(discover::CATEGORIES.len() - 1);
        if idx != self.disc.sel {
            self.disc.sub = 0;
        }
        self.disc.sel = idx;
        self.load_current(fx);
    }

    pub fn load_current(&mut self, fx: &mut Vec<Effect>) {
        let (key, id, ptype, label) = self.current_partition();
        self.disc.rooms.clear();
        self.disc.cursor = None;
        self.disc.offset = 0;
        self.disc.exhausted = false;
        self.disc.fallback = false;
        self.disc.err = None;
        self.disc.loading = true;
        self.disc.loaded_key = Some(key.clone());
        self.status = format!("拉取「{label}」…");
        self.spawn_page(key, id, ptype, 0, false, false, fx);
    }

    pub fn load_more(&mut self, fx: &mut Vec<Effect>) {
        if self.disc.loading {
            return;
        }
        let (key, id, ptype, label) = self.current_partition();
        if self.disc.loaded_key.as_deref() != Some(key.as_str()) {
            self.load_current(fx);
            return;
        }
        if self.disc.fallback {
            self.status = format!("「{label}」当前是热榜回退数据，不能翻页");
            return;
        }
        if self.disc.exhausted {
            self.status = format!("「{label}」已看完（{} 个）", self.disc.rooms.len());
            return;
        }
        let offset = self.disc.offset;
        self.disc.loading = true;
        self.disc.err = None;
        self.status = format!("拉取「{label}」下一批…");
        self.spawn_page(key, id, ptype, offset, true, false, fx);
    }

    pub fn change_sub(&mut self, sub: usize, fx: &mut Vec<Effect>) {
        if discover::CATEGORIES[self.disc.sel].key != "4_103" {
            return;
        }
        let sub = sub.min(discover::GAME_SUBS.len());
        if self.disc.sub == sub {
            return;
        }
        self.disc.sub = sub;
        self.load_current(fx);
    }

    pub fn toggle_sort(&mut self) {
        self.disc.sort_asc = !self.disc.sort_asc;
        self.sort_rooms();
        self.status = if self.disc.sort_asc {
            "人数升序：小主播在前".into()
        } else {
            "人数降序：大主播在前".into()
        };
    }

    fn sort_rooms(&mut self) {
        let keep = self
            .disc
            .cursor
            .and_then(|ix| self.disc.rooms.get(ix).map(|room| room.rid.clone()));
        let asc = self.disc.sort_asc;
        self.disc.rooms.sort_by(|a, b| {
            let ord = a.viewers.cmp(&b.viewers);
            if asc {
                ord
            } else {
                ord.reverse()
            }
        });
        self.disc.cursor = keep
            .and_then(|rid| self.disc.rooms.iter().position(|r| r.rid == rid))
            .or(if self.disc.rooms.is_empty() {
                None
            } else {
                Some(0)
            });
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_page(
        &mut self,
        key: String,
        id: &'static str,
        ptype: &'static str,
        offset: usize,
        append: bool,
        fresh: bool,
        fx: &mut Vec<Effect>,
    ) {
        self.disc.request_id = self.disc.request_id.wrapping_add(1);
        self.disc.pending_append = append;
        self.disc.pending_fresh = fresh;
        fx.push(Effect::FetchPage {
            request_id: self.disc.request_id,
            key,
            id,
            ptype,
            offset,
            append,
            fresh,
        });
    }

    /// 处理一页结果；过期请求返回 `false`。
    pub fn on_page(&mut self, request_id: u64, result: Result<Page, String>) -> bool {
        if request_id != self.disc.request_id {
            return false;
        }
        match result {
            Ok(page) => {
                self.apply_page(page, self.disc.pending_append, self.disc.pending_fresh);
                true
            }
            Err(err) => {
                self.disc.loading = false;
                self.disc.err = Some(err.clone());
                self.status = format!("拉取失败：{err}");
                true
            }
        }
    }

    fn apply_page(&mut self, page: Page, append: bool, fresh: bool) {
        let (key, ..) = self.current_partition();
        let raw_count = page.rooms.len();
        let key_seen = self.disc.seen.entry(key.clone()).or_default();
        if fresh {
            key_seen.clear();
        }

        let mut added = 0usize;
        if append {
            let mut existing: HashSet<String> =
                self.disc.rooms.iter().map(|r| r.rid.clone()).collect();
            for room in page.rooms {
                if !existing.insert(room.rid.clone()) {
                    continue;
                }
                key_seen.insert(room.rid.clone());
                self.disc.rooms.push(room);
                added += 1;
            }
        } else {
            let mut dedup = HashSet::new();
            let mut rooms = Vec::with_capacity(raw_count);
            for room in page.rooms {
                if !dedup.insert(room.rid.clone()) {
                    continue;
                }
                key_seen.insert(room.rid.clone());
                rooms.push(room);
            }
            added = rooms.len();
            self.disc.rooms = rooms;
        }

        self.disc.loading = false;
        self.disc.err = None;
        self.disc.offset = page.next_offset;
        self.disc.exhausted = page.exhausted;
        self.disc.fallback = page.fallback;
        if self.disc.cursor.is_none() && !self.disc.rooms.is_empty() {
            self.disc.cursor = Some(0);
        }
        self.status = format!(
            "本页 {} 个，当前共 {} 个{}{}",
            raw_count,
            self.disc.rooms.len(),
            if added < raw_count {
                "（去重后）"
            } else {
                ""
            },
            if page.fallback { "，热榜回退" } else { "" },
        );
    }

    // ---------------------------------------------------------------- 选择 / 动作

    pub fn move_selection(&mut self, delta: isize) {
        match self.screen {
            Screen::Quality if !self.cands.is_empty() => {
                let max = self.cands.len() as isize - 1;
                self.sel = (self.sel as isize + delta).clamp(0, max) as usize;
            }
            Screen::Discover if !self.disc.rooms.is_empty() => {
                let max = self.disc.rooms.len() as isize - 1;
                let cur = self.disc.cursor.unwrap_or(0) as isize;
                self.disc.cursor = Some((cur + delta).clamp(0, max) as usize);
            }
            _ => {}
        }
    }

    fn confirm(&mut self, fx: &mut Vec<Effect>) {
        match self.screen {
            Screen::Quality => self.play_selected(fx),
            Screen::Discover => {
                let Some(room) = self.disc.cursor.and_then(|ix| self.disc.rooms.get(ix)) else {
                    return;
                };
                let rid = room.rid.clone();
                self.input = rid.clone();
                fx.push(Effect::SetInput(rid));
                self.begin_resolve(fx);
            }
            Screen::Player => fx.push(Effect::TogglePause),
            _ => {}
        }
    }

    fn play_selected(&mut self, fx: &mut Vec<Effect>) {
        let Some(cand) = self.cands.get(self.sel) else {
            return;
        };
        let Some(room) = self.room.clone() else {
            return;
        };
        let url = cand.url.clone();
        let quality = cand.display_name();
        let title = format!("{} · {}", room.nick, room.title);
        self.error = None;
        fx.push(Effect::Play {
            url,
            title,
            rid: room.rid,
            nick: room.nick,
            room_title: room.title,
            quality,
        });
    }

    fn reload(&mut self, fx: &mut Vec<Effect>) {
        match self.screen {
            Screen::Quality => self.begin_resolve(fx),
            Screen::Discover => self.load_current(fx),
            Screen::Player => fx.push(Effect::ReloadPlayer),
            _ => {}
        }
    }

    fn load_more_action(&mut self, fx: &mut Vec<Effect>) {
        match self.screen {
            Screen::Quality => self.reprobe(fx),
            Screen::Discover => self.load_more(fx),
            _ => {}
        }
    }

    fn sort_action(&mut self) {
        if self.screen == Screen::Discover {
            self.toggle_sort();
        }
    }

    // ---------------------------------------------------------------- 播放回写

    pub fn on_play_started(&mut self, quality: &str) {
        self.screen = Screen::Player;
        self.status = format!("内嵌播放 · {quality}");
    }

    pub fn on_play_unavailable(&mut self, err: &str) {
        self.status = format!("内嵌播放不可用（{err}），改用系统 mpv");
    }

    /// 外部 mpv 退出（退出码 0 才记历史）。
    pub fn on_external_exit(&mut self, ok: bool, rid: &str, nick: &str, title: &str) {
        if ok {
            self.history.add(rid, nick, title);
            self.status = "mpv 已退出".into();
        } else {
            self.status = "mpv 退出码非 0".into();
        }
    }

    pub fn record_play(&mut self, rid: &str, nick: &str, title: &str) {
        self.history.add(rid, nick, title);
    }

    pub fn size_of_history(&self) -> usize {
        self.history.entries().len()
    }

    // ---------------------------------------------------------------- 页面模型

    /// 当前页面应该显示什么（渲染层和测试共用）。
    pub fn page(&self) -> Snapshot<'_> {
        Snapshot { state: self }
    }
}

// ---------------------------------------------------------------- 页面模型

/// 一页画面的只读视图。`Display` 出来的就是给 trace 看的文本。
#[derive(Clone, Copy)]
pub struct Snapshot<'a> {
    state: &'a AppState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryRow {
    pub ix: usize,
    pub rid: String,
    pub nick: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QualityRow {
    pub ix: usize,
    pub selected: bool,
    pub quality: String,
    pub res: String,
    pub proto: String,
    pub conn: String,
    pub latency: String,
    pub pending: bool,
    pub ok: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoverRow {
    pub ix: usize,
    pub selected: bool,
    pub rid: String,
    pub nick: String,
    pub title: String,
    pub online: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tab {
    pub ix: usize,
    pub name: String,
    pub selected: bool,
}

impl<'a> Snapshot<'a> {
    pub fn screen(&self) -> Screen {
        self.state.screen
    }

    pub fn status(&self) -> &str {
        &self.state.status
    }

    pub fn error(&self) -> Option<&str> {
        self.state.error.as_deref()
    }

    pub fn input(&self) -> &str {
        &self.state.input
    }

    pub fn history(&self) -> Vec<HistoryRow> {
        self.state
            .history
            .entries()
            .iter()
            .enumerate()
            .map(|(ix, e)| HistoryRow {
                ix,
                rid: e.rid.clone(),
                nick: e.nick.clone(),
                title: e.title.clone(),
            })
            .collect()
    }

    pub fn room(&self) -> Option<&Room> {
        self.state.room.as_ref()
    }

    pub fn quality_rows(&self) -> Vec<QualityRow> {
        self.state
            .cands
            .iter()
            .enumerate()
            .map(|(ix, c)| QualityRow {
                ix,
                selected: ix == self.state.sel,
                quality: c.display_name(),
                res: if c.res.is_empty() {
                    "-".into()
                } else if c.fps > 0 {
                    format!("{}@{}", c.res, c.fps)
                } else {
                    c.res.clone()
                },
                proto: c.proto.as_str().to_string(),
                conn: if !c.probe.done {
                    "探测中…".into()
                } else if c.probe.ok() {
                    format!("可用 {}", c.probe.code)
                } else {
                    format!("失败 {}", c.probe.code)
                },
                latency: if c.probe.done {
                    format!("{} ms", c.probe.ms)
                } else {
                    "-".into()
                },
                pending: !c.probe.done,
                ok: c.probe.ok(),
            })
            .collect()
    }

    pub fn probing(&self) -> bool {
        self.state.cands.iter().any(|c| !c.probe.done)
    }

    pub fn categories(&self) -> Vec<Tab> {
        discover::CATEGORIES
            .iter()
            .enumerate()
            .map(|(ix, cat)| Tab {
                ix,
                name: cat.name.to_string(),
                selected: ix == self.state.disc.sel,
            })
            .collect()
    }

    pub fn game_subs(&self) -> Option<Vec<Tab>> {
        if discover::CATEGORIES[self.state.disc.sel].key != "4_103" {
            return None;
        }
        let mut tabs = vec![Tab {
            ix: 0,
            name: "综合".into(),
            selected: self.state.disc.sub == 0,
        }];
        for (ix, sub) in discover::GAME_SUBS.iter().enumerate() {
            tabs.push(Tab {
                ix: ix + 1,
                name: sub.name.to_string(),
                selected: self.state.disc.sub == ix + 1,
            });
        }
        Some(tabs)
    }

    pub fn discover_label(&self) -> String {
        self.state.current_partition().3
    }

    pub fn discover_rows(&self) -> Vec<DiscoverRow> {
        self.state
            .disc
            .rooms
            .iter()
            .enumerate()
            .map(|(ix, r)| DiscoverRow {
                ix,
                selected: self.state.disc.cursor == Some(ix),
                rid: r.rid.clone(),
                nick: if r.nick.is_empty() {
                    r.rid.clone()
                } else {
                    r.nick.clone()
                },
                title: r.title.clone(),
                online: r.online.clone(),
            })
            .collect()
    }

    pub fn discover_count_label(&self) -> String {
        if self.state.disc.loading {
            "加载中…".into()
        } else {
            format!("{} 个房间", self.state.disc.rooms.len())
        }
    }

    pub fn sort_label(&self) -> String {
        if self.state.disc.sort_asc {
            "人数 ↑".into()
        } else {
            "人数 ↓".into()
        }
    }

    pub fn playing(&self) -> bool {
        self.state.screen == Screen::Player
    }
}

impl std::fmt::Display for Snapshot<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "screen = {}", self.screen().name())?;
        if let Some(err) = self.error() {
            writeln!(f, "error  = {err}")?;
        }
        writeln!(f, "status = {}", self.status())?;
        if !self.input().is_empty() {
            writeln!(f, "input  = {}", self.input())?;
        }
        match self.screen() {
            Screen::Home => {
                let rows = self.history();
                writeln!(
                    f,
                    "history = {} 条{}",
                    rows.len(),
                    if rows.is_empty() { "（空）" } else { "" }
                )?;
                for r in rows {
                    writeln!(f, "  [{}] {}  {}  {}", r.ix, r.nick, r.rid, r.title)?;
                }
            }
            Screen::Loading => {}
            Screen::Quality => {
                if let Some(room) = self.room() {
                    writeln!(
                        f,
                        "room = {} · {}（在线 {}）",
                        room.nick, room.title, room.online
                    )?;
                }
                for r in self.quality_rows() {
                    writeln!(
                        f,
                        "  {}{}  {}  {}  {}  {}  {}",
                        if r.selected { ">" } else { " " },
                        r.ix,
                        r.quality,
                        r.res,
                        r.proto,
                        r.conn,
                        r.latency
                    )?;
                }
            }
            Screen::Discover => {
                let cats: Vec<String> = self
                    .categories()
                    .into_iter()
                    .map(|t| {
                        if t.selected {
                            format!("▸{}", t.name)
                        } else {
                            t.name
                        }
                    })
                    .collect();
                writeln!(f, "tabs = {}", cats.join(" "))?;
                if let Some(subs) = self.game_subs() {
                    let subs: Vec<String> = subs
                        .into_iter()
                        .map(|t| {
                            if t.selected {
                                format!("▸{}", t.name)
                            } else {
                                t.name
                            }
                        })
                        .collect();
                    writeln!(f, "subs = {}", subs.join(" "))?;
                }
                writeln!(
                    f,
                    "header = {} · {} · {}",
                    self.discover_label(),
                    self.discover_count_label(),
                    self.sort_label()
                )?;
                for r in self.discover_rows() {
                    writeln!(
                        f,
                        "  {}{}  {}  {}  {}",
                        if r.selected { ">" } else { " " },
                        r.ix + 1,
                        r.nick,
                        r.title,
                        r.online
                    )?;
                }
            }
            Screen::Player => {}
        }
        Ok(())
    }
}

impl AppState {
    pub fn history_entry(&self, ix: usize) -> Option<&Entry> {
        self.history.entries().get(ix)
    }
}
