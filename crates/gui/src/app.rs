//! 应用根视图：页面路由 + 解析/找直播的异步状态。

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use dy_live_core::discover::{self, RoomCard};
use dy_live_core::douyin::{self, Candidate, Probe, Room};
use dy_live_core::history::{self, Entry, History};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme as _, Sizable as _};
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Home,
    Loading,
    Quality,
    Discover,
}

actions!(
    dylive,
    [
        GoHomeAction,
        OpenDiscoverAction,
        MoveUpAction,
        MoveDownAction,
        ConfirmAction,
        ReloadAction,
        LoadMoreAction,
        SortAction,
        PlayAction
    ]
);

/// 找直播页状态（对齐 TUI 的 `app::Discover`）。
#[derive(Default)]
struct DiscoverState {
    sel: usize,
    sub: usize,
    rooms: Vec<RoomCard>,
    cursor: Option<usize>,
    loading: bool,
    err: Option<String>,
    loaded_key: Option<String>,
    offset: usize,
    exhausted: bool,
    fallback: bool,
    sort_asc: bool,
    seen: HashMap<String, HashSet<String>>,
    request_id: u64,
}

pub struct DyLive {
    input: Entity<InputState>,
    focus_handle: FocusHandle,
    focused_once: bool,
    screen: Screen,
    history: History,

    room: Option<Room>,
    cands: Vec<Candidate>,
    sel: usize,

    disc: DiscoverState,

    status: String,
    error: Option<String>,

    resolve_task: Option<Task<()>>,
    discover_task: Option<Task<()>>,
    play_task: Option<Task<()>>,

    _input_sub: Subscription,
}

/// 并发探测（最多 4 路），与 TUI 的 `probe_many` 一致。
fn probe_all(urls: Vec<String>) -> Vec<Probe> {
    let n = urls.len();
    let mut out = vec![Probe::PENDING; n];
    if n == 0 {
        return out;
    }
    let next = Arc::new(AtomicUsize::new(0));
    let collected = std::sync::Mutex::new(Vec::<(usize, Probe)>::new());
    std::thread::scope(|s| {
        for _ in 0..n.min(4) {
            let next = Arc::clone(&next);
            let urls = &urls;
            let collected = &collected;
            s.spawn(move || loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                if i >= n {
                    break;
                }
                let probe = douyin::probe(&urls[i]);
                if let Ok(mut guard) = collected.lock() {
                    guard.push((i, probe));
                }
            });
        }
    });
    for (i, probe) in collected.into_inner().unwrap_or_default() {
        out[i] = probe;
    }
    out
}

impl DyLive {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let history = History::load();
        let first_rid = history.entries().first().map(|e| e.rid.clone());

        let input = cx.new(|cx| {
            let mut state =
                InputState::new(window, cx).placeholder("房间号或链接，例如 456497901213");
            if let Some(rid) = first_rid.clone() {
                state = state.default_value(rid);
            }
            state
        });

        let input_sub = cx.subscribe_in(&input, window, |this, state, event, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                let value = state.read(cx).value();
                this.input
                    .update(cx, |s, cx| s.set_value(value, window, cx));
                this.start_resolve(cx);
            }
        });

        Self {
            input,
            focus_handle: cx.focus_handle(),
            focused_once: false,
            screen: Screen::Home,
            history,
            room: None,
            cands: Vec::new(),
            sel: 0,
            disc: DiscoverState::default(),
            status: "输入房间号，或去「找直播」挑一个".into(),
            error: None,
            resolve_task: None,
            discover_task: None,
            play_task: None,
            _input_sub: input_sub,
        }
    }

    // ---------------------------------------------------------------- 解析

    fn start_resolve(&mut self, cx: &mut Context<Self>) {
        let Some(rid) = douyin::normalize_rid(&self.input.read(cx).value()) else {
            self.error = Some(
                "房间号或链接不对（例：456497901213 或 https://live.douyin.com/456497901213）"
                    .into(),
            );
            self.screen = Screen::Home;
            cx.notify();
            return;
        };

        self.error = None;
        self.room = None;
        self.cands.clear();
        self.sel = 0;
        self.screen = Screen::Loading;
        self.status = format!("解析直播间 {rid} …");
        self.resolve_task = None;
        cx.notify();

        self.resolve_task = Some(cx.spawn(async move |this, cx| {
            let resolved = cx
                .background_spawn({
                    let rid = rid.clone();
                    async move { douyin::resolve(&rid) }
                })
                .await;

            let (room, cands) = match resolved {
                Ok(pair) => pair,
                Err(err) => {
                    _ = this.update(cx, |view, cx| {
                        view.error = Some(err);
                        view.screen = Screen::Home;
                        view.status = "解析失败".into();
                        cx.notify();
                    });
                    return;
                }
            };

            let urls: Vec<String> = cands.iter().map(|c| c.url.clone()).collect();
            let room_for_update = room.clone();
            let cands_for_update = cands.clone();
            _ = this.update(cx, |view, cx| {
                view.room = Some(room_for_update);
                view.cands = cands_for_update;
                view.sel = 0;
                view.screen = Screen::Quality;
                view.status = "解析完成，正在测连通…".into();
                cx.notify();
            });

            let probes = cx.background_spawn(async move { probe_all(urls) }).await;

            _ = this.update(cx, |view, cx| {
                for (cand, probe) in view.cands.iter_mut().zip(probes) {
                    cand.probe = probe;
                }
                view.status = "测速完成，选一档播放".into();
                cx.notify();
            });
        }));
    }

    fn reprobe(&mut self, cx: &mut Context<Self>) {
        if self.cands.is_empty() {
            return;
        }
        let urls: Vec<String> = self.cands.iter().map(|c| c.url.clone()).collect();
        self.status = "重新测连通…".into();
        cx.notify();
        self.resolve_task = Some(cx.spawn(async move |this, cx| {
            let probes = cx.background_spawn(async move { probe_all(urls) }).await;
            _ = this.update(cx, |view, cx| {
                for (cand, probe) in view.cands.iter_mut().zip(probes) {
                    cand.probe = probe;
                }
                view.status = "测速完成".into();
                cx.notify();
            });
        }));
    }

    // ---------------------------------------------------------------- 播放（M2 临时：外部 mpv）

    fn play_selected(&mut self, cx: &mut Context<Self>) {
        let Some(cand) = self.cands.get(self.sel) else {
            return;
        };
        let url = cand.url.clone();
        let Some(room) = self.room.clone() else {
            return;
        };
        let title = format!("{} · {}", room.nick, room.title);

        self.error = None;
        self.status = "启动系统 mpv …（M3 会换成内嵌播放）".into();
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
                    Ok(true) => {
                        view.history.add(&room.rid, &room.nick, &room.title);
                        view.status = "mpv 已退出".into();
                    }
                    Ok(false) => view.status = "mpv 退出码非 0".into(),
                    Err(err) => view.error = Some(err),
                }
                cx.notify();
            });
        }));
    }

    // ---------------------------------------------------------------- 找直播

    fn open_discover(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.screen = Screen::Discover;
        let (key, ..) = self.current_partition();
        if self.disc.loaded_key.as_deref() != Some(key.as_str()) {
            self.load_current(cx);
        }
        cx.notify();
    }

    fn current_partition(&self) -> (String, &'static str, &'static str, String) {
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

    fn load_category(&mut self, idx: usize, cx: &mut Context<Self>) {
        let idx = idx.min(discover::CATEGORIES.len() - 1);
        if idx != self.disc.sel {
            self.disc.sub = 0;
        }
        self.disc.sel = idx;
        self.load_current(cx);
    }

    fn load_current(&mut self, cx: &mut Context<Self>) {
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
        cx.notify();
        self.spawn_page(key, id, ptype, 0, false, false, cx);
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.disc.loading {
            return;
        }
        let (key, id, ptype, label) = self.current_partition();
        if self.disc.loaded_key.as_deref() != Some(key.as_str()) {
            self.load_current(cx);
            return;
        }
        if self.disc.fallback {
            self.status = format!("「{label}」当前是热榜回退数据，不能翻页");
            cx.notify();
            return;
        }
        if self.disc.exhausted {
            self.status = format!("「{label}」已看完（{} 个）", self.disc.rooms.len());
            cx.notify();
            return;
        }
        let offset = self.disc.offset;
        self.disc.loading = true;
        self.disc.err = None;
        self.status = format!("拉取「{label}」下一批…");
        cx.notify();
        self.spawn_page(key, id, ptype, offset, true, false, cx);
    }

    fn change_sub(&mut self, sub: usize, cx: &mut Context<Self>) {
        if self.disc.sub == sub {
            return;
        }
        self.disc.sub = sub;
        self.load_current(cx);
    }

    fn toggle_sort(&mut self, cx: &mut Context<Self>) {
        self.disc.sort_asc = !self.disc.sort_asc;
        self.sort_rooms();
        self.status = if self.disc.sort_asc {
            "人数升序：小主播在前".into()
        } else {
            "人数降序：大主播在前".into()
        };
        cx.notify();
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
        cx: &mut Context<Self>,
    ) {
        self.disc.request_id = self.disc.request_id.wrapping_add(1);
        let request_id = self.disc.request_id;
        self.discover_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(
                    async move { discover::fetch_page(&key, id, ptype, offset, fresh) },
                )
                .await;

            _ = this.update(cx, |view, cx| {
                if view.disc.request_id != request_id {
                    return;
                }
                match result {
                    Ok(page) => view.apply_page(page, append, fresh),
                    Err(err) => {
                        view.disc.loading = false;
                        view.disc.err = Some(err.clone());
                        view.status = format!("拉取失败：{err}");
                    }
                }
                cx.notify();
            });
        }));
    }

    fn apply_page(&mut self, page: discover::Page, append: bool, fresh: bool) {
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

    // ---------------------------------------------------------------- 页面

    fn go_home(&mut self, cx: &mut Context<Self>) {
        self.screen = Screen::Home;
        self.error = None;
        cx.notify();
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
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
            _ => return,
        }
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.screen {
            Screen::Quality => self.play_selected(cx),
            Screen::Discover => {
                let Some(ix) = self.disc.cursor else { return };
                let Some(room) = self.disc.rooms.get(ix) else {
                    return;
                };
                let rid = room.rid.clone();
                self.input
                    .update(cx, |state, cx| state.set_value(rid, window, cx));
                self.start_resolve(cx);
            }
            _ => {}
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        match self.screen {
            Screen::Quality => self.start_resolve(cx),
            Screen::Discover => self.load_current(cx),
            _ => {}
        }
    }

    fn load_more_action(&mut self, cx: &mut Context<Self>) {
        match self.screen {
            Screen::Quality => self.reprobe(cx),
            Screen::Discover => self.load_more(cx),
            _ => {}
        }
    }

    fn sort_action(&mut self, cx: &mut Context<Self>) {
        if self.screen == Screen::Discover {
            self.toggle_sort(cx);
        }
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
                            .on_click(cx.listener(|this, _, _, cx| this.go_home(cx))),
                    )
                    .child(
                        Button::new("nav-discover")
                            .label("找直播")
                            .when(self.screen == Screen::Discover, |b| b.ghost())
                            .on_click(cx.listener(|this, _, _, cx| this.open_discover(cx))),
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
        let entries: Vec<Entry> = self.history.entries().to_vec();
        let history_rows = entries.into_iter().enumerate().map(|(ix, entry)| {
            let rid = entry.rid.clone();
            let rid_for_click = rid.clone();
            let rid_for_input = rid.clone();
            h_flex()
                .id(("history", ix))
                .items_center()
                .gap_3()
                .px_3()
                .py_2()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(cx.theme().accent))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.input.update(cx, |state, cx| {
                        state.set_value(rid_for_input.clone(), window, cx)
                    });
                    this.start_resolve(cx);
                }))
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
                    .child(
                        Button::new("resolve")
                            .primary()
                            .label("解析")
                            .on_click(cx.listener(|this, _, _, cx| this.start_resolve(cx))),
                    )
                    .child(
                        Button::new("goto-discover")
                            .label("找直播")
                            .on_click(cx.listener(|this, _, _, cx| this.open_discover(cx))),
                    ),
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
                                    .child(format!("{} 条", self.history.entries().len())),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("history-list")
                            .flex_1()
                            .min_h_0()
                            .gap_1()
                            .overflow_y_scroll()
                            .when(self.history.is_empty(), |list| {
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
        let Some(room) = self.room.clone() else {
            return self.render_loading(cx);
        };
        let probing = self.cands.iter().any(|c| !c.probe.done);
        let selected = self.sel;

        let rows = self.cands.iter().enumerate().map(|(ix, cand)| {
            let is_selected = ix == selected;
            h_flex()
                .id(("quality", ix))
                .items_center()
                .gap_3()
                .px_4()
                .py_2()
                .cursor_pointer()
                .when(is_selected, |row| row.bg(cx.theme().primary.opacity(0.16)))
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
                        .child(cand.display_name()),
                )
                .child(div().w_32().flex_shrink_0().child(if cand.res.is_empty() {
                    "-".to_string()
                } else if cand.fps > 0 {
                    format!("{}@{}", cand.res, cand.fps)
                } else {
                    cand.res.clone()
                }))
                .child(
                    div()
                        .w_16()
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(cand.proto.as_str()),
                )
                .child(
                    div()
                        .w_20()
                        .flex_shrink_0()
                        .text_sm()
                        .when(cand.probe.ok(), |d| d.text_color(cx.theme().primary))
                        .child(if !cand.probe.done {
                            "探测中…".to_string()
                        } else if cand.probe.ok() {
                            format!("可用 {}", cand.probe.code)
                        } else {
                            format!("失败 {}", cand.probe.code)
                        }),
                )
                .child(
                    div()
                        .w_20()
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(if cand.probe.done {
                            format!("{} ms", cand.probe.ms)
                        } else {
                            "-".to_string()
                        }),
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
                    .gap_2()
                    .child(
                        Button::new("play")
                            .primary()
                            .label(if probing {
                                "播放（还在测速）"
                            } else {
                                "播放（系统 mpv）"
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.play_selected(cx))),
                    )
                    .child(
                        Button::new("reprobe")
                            .label("重新测速")
                            .on_click(cx.listener(|this, _, _, cx| this.reprobe(cx))),
                    )
                    .child(
                        Button::new("reparse")
                            .label("重新解析")
                            .on_click(cx.listener(|this, _, _, cx| this.start_resolve(cx))),
                    )
                    .child(
                        Button::new("quality-back")
                            .label("返回")
                            .on_click(cx.listener(|this, _, _, cx| this.go_home(cx))),
                    ),
            )
            .into_any_element()
    }

    fn render_discover(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let selected_cat = self.disc.sel;
        let selected_sub = self.disc.sub;
        let is_game = discover::CATEGORIES[selected_cat].key == "4_103";

        let cats = discover::CATEGORIES.iter().enumerate().map(|(ix, cat)| {
            Button::new(("cat", ix))
                .label(cat.name)
                .when(ix == selected_cat, |b| b.primary())
                .on_click(cx.listener(move |this, _, _, cx| this.load_category(ix, cx)))
        });

        let subs = is_game.then(|| {
            let mut items: Vec<AnyElement> = Vec::new();
            items.push(
                Button::new("sub-all")
                    .label("综合")
                    .when(selected_sub == 0, |b| b.primary())
                    .on_click(cx.listener(|this, _, _, cx| this.change_sub(0, cx)))
                    .into_any_element(),
            );
            for (ix, sub) in discover::GAME_SUBS.iter().enumerate() {
                let idx = ix + 1;
                items.push(
                    Button::new(("sub", ix))
                        .label(sub.name)
                        .when(idx == selected_sub, |b| b.primary())
                        .on_click(cx.listener(move |this, _, _, cx| this.change_sub(idx, cx)))
                        .into_any_element(),
                );
            }
            h_flex()
                .id("sub-tabs")
                .gap_1()
                .px_4()
                .pb_2()
                .overflow_x_scroll()
                .children(items)
                .into_any_element()
        });

        let cursor = self.disc.cursor;
        let rooms = self.disc.rooms.iter().enumerate().map(|(ix, room)| {
            let rid = room.rid.clone();
            h_flex()
                .id(("room", ix))
                .items_center()
                .gap_3()
                .px_4()
                .py_2()
                .cursor_pointer()
                .when(cursor == Some(ix), |row| {
                    row.bg(cx.theme().primary.opacity(0.16))
                })
                .hover(|s| s.bg(cx.theme().accent))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.input
                        .update(cx, |state, cx| state.set_value(rid.clone(), window, cx));
                    this.start_resolve(cx);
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
                        .child(
                            div()
                                .font_medium()
                                .truncate()
                                .child(if room.nick.is_empty() {
                                    room.rid.clone()
                                } else {
                                    room.nick.clone()
                                }),
                        )
                        .child(
                            div()
                                .text_sm()
                                .truncate()
                                .text_color(cx.theme().muted_foreground)
                                .child(room.title.clone()),
                        ),
                )
                .child(
                    div()
                        .w_24()
                        .flex_shrink_0()
                        .text_right()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(room.online.clone()),
                )
                .into_any_element()
        });

        let label = self.current_partition().3;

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
                                    .child(if self.disc.loading {
                                        "加载中…".to_string()
                                    } else {
                                        format!("{} 个房间", self.disc.rooms.len())
                                    }),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("sort")
                                    .small()
                                    .label(if self.disc.sort_asc {
                                        "人数 ↑"
                                    } else {
                                        "人数 ↓"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_sort(cx))),
                            )
                            .child(
                                Button::new("reload")
                                    .small()
                                    .label("刷新")
                                    .on_click(cx.listener(|this, _, _, cx| this.load_current(cx))),
                            )
                            .child(
                                Button::new("more")
                                    .small()
                                    .label("下一批")
                                    .on_click(cx.listener(|this, _, _, cx| this.load_more(cx))),
                            ),
                    ),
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
        };

        v_flex()
            .size_full()
            .track_focus(&self.focus_handle)
            .key_context(if self.screen == Screen::Home {
                "DyLive"
            } else {
                "DyLive Page"
            })
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_action(cx.listener(|this, _: &GoHomeAction, _, cx| this.go_home(cx)))
            .on_action(cx.listener(|this, _: &OpenDiscoverAction, _, cx| this.open_discover(cx)))
            .on_action(cx.listener(|this, _: &MoveUpAction, _, cx| this.move_selection(-1, cx)))
            .on_action(cx.listener(|this, _: &MoveDownAction, _, cx| this.move_selection(1, cx)))
            .on_action(cx.listener(|this, _: &ConfirmAction, window, cx| this.confirm(window, cx)))
            .on_action(cx.listener(|this, _: &ReloadAction, _, cx| this.reload(cx)))
            .on_action(cx.listener(|this, _: &LoadMoreAction, _, cx| this.load_more_action(cx)))
            .on_action(cx.listener(|this, _: &SortAction, _, cx| this.sort_action(cx)))
            .on_action(cx.listener(|this, _: &PlayAction, _, cx| this.play_selected(cx)))
            .child(self.render_header(cx))
            .child(body)
            .child(self.render_status(cx))
    }
}

/// 让未使用的 `history` 模块路径保持显式引用，避免 clippy 误报。
#[allow(dead_code)]
fn _cache_dir() -> std::path::PathBuf {
    history::cache_dir()
}
