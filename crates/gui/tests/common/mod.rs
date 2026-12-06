//! 用户模拟驱动器：把「按键 / 点击 / 输入」翻译成 `AppState` 的动作，
//! 每一步都记录状态跳转和当时画面的文本模型。
//!
//! 失败时会把整条 trace 打出来，方便对照「这个点击之后到底发生了什么」。

#![allow(dead_code)]

pub mod desktop;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use dy_live_core::discover::{self, Page, RoomCard};
use dy_live_core::douyin::{Candidate, Probe, Proto, Room};
use dy_live_core::history::History;
use dy_live_gui::state::{Action, AppState, Effect, Screen};

static SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
pub struct Step {
    pub n: usize,
    pub action: String,
    pub screen: String,
    pub effects: Vec<Effect>,
    pub page: String,
    pub violations: Vec<String>,
}

pub struct Sim {
    pub state: AppState,
    /// 到目前为止状态机要求视图层做过的所有副作用
    pub effects: Vec<Effect>,
    pub steps: Vec<Step>,
    /// 明确接受的「当前已知问题」，匹配到的不算失败
    allowed: Vec<String>,
    history_path: PathBuf,
}

impl Sim {
    pub fn new() -> Self {
        let seq = SEQ.fetch_add(1, Ordering::SeqCst);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "dy-gui-sim-{}-{seq}-{nanos}.tsv",
            std::process::id()
        ));
        Self::with_history_file(path)
    }

    pub fn with_history(rows: &[(&str, &str, &str)]) -> Self {
        let mut sim = Self::new();
        for (rid, nick, title) in rows {
            sim.state.history.add(rid, nick, title);
        }
        sim
    }

    fn with_history_file(path: PathBuf) -> Self {
        let history = History::load_from(&path);
        let mut sim = Self {
            state: AppState::new(history),
            effects: Vec::new(),
            steps: Vec::new(),
            allowed: Vec::new(),
            history_path: path,
        };
        sim.record("启动", Vec::new());
        sim
    }

    // ------------------------------------------------------------ 输入

    /// 逐字符输入（每个字符都是一步，方便看哪个字符触发了状态变化）。
    pub fn type_text(&mut self, text: &str) {
        for ch in text.chars() {
            let mut next = self.state.input.clone();
            next.push(ch);
            self.state.set_input(next);
            self.record(format!("输入字符 {ch:?}"), Vec::new());
        }
    }

    pub fn backspace(&mut self) {
        let mut next = self.state.input.clone();
        next.pop();
        self.state.set_input(next);
        self.record("退格", Vec::new());
    }

    pub fn clear_input(&mut self) {
        self.state.set_input("");
        self.record("清空输入框", Vec::new());
    }

    // ------------------------------------------------------------ 动作

    /// 键盘动作（对应 main.rs 的 KeyBinding）。
    pub fn press(&mut self, action: Action, label: &str) {
        let mut fx = Vec::new();
        self.state.dispatch(action, &mut fx);
        self.record(label, fx);
    }

    pub fn up(&mut self) {
        self.press(Action::MoveUp, "↑");
    }
    pub fn down(&mut self) {
        self.press(Action::MoveDown, "↓");
    }
    pub fn enter(&mut self) {
        self.press(Action::Confirm, "Enter");
    }
    pub fn escape(&mut self) {
        // 对齐 app.rs：播放页 Esc 只回清晰度页，其它页面回首页。
        if self.state.screen == Screen::Player {
            let mut fx = Vec::new();
            self.state.dispatch(Action::GoHome, &mut fx);
            self.state.screen = Screen::Quality;
            self.state.status = "选一档播放".into();
            self.record("Esc（播放页 → 清晰度）", fx);
            return;
        }
        self.press(Action::GoHome, "Esc");
    }
    pub fn tab(&mut self) {
        self.press(Action::OpenDiscover, "Tab 找直播");
    }
    pub fn shift_r(&mut self) {
        self.press(Action::Reload, "Shift-R 重来");
    }
    pub fn r(&mut self) {
        self.press(Action::LoadMore, "r 下一批 / 重测");
    }
    pub fn s(&mut self) {
        self.press(Action::Sort, "s 排序");
    }
    pub fn p(&mut self) {
        self.press(Action::Play, "p 播放");
    }

    /// 输入框回车（GUI 里由 Input 的 PressEnter 触发）。
    pub fn submit(&mut self) {
        let mut fx = Vec::new();
        self.state.begin_resolve(&mut fx);
        self.record("输入框回车", fx);
    }

    /// 点击分区按钮 / 游戏子分区按钮。
    pub fn click_category(&mut self, ix: usize) {
        let name = discover::CATEGORIES.get(ix).map(|c| c.name).unwrap_or("?");
        let mut fx = Vec::new();
        self.state.load_category(ix, &mut fx);
        self.record(format!("点击分区「{name}」"), fx);
    }

    pub fn click_sub(&mut self, sub: usize) {
        let mut fx = Vec::new();
        self.state.change_sub(sub, &mut fx);
        self.record(format!("点击游戏子分区 #{sub}"), fx);
    }

    /// 点击「刷新」。
    pub fn click_refresh(&mut self) {
        let mut fx = Vec::new();
        self.state.load_current(&mut fx);
        self.record("点击「刷新」", fx);
    }

    /// 点击「下一批」。
    pub fn click_more(&mut self) {
        let mut fx = Vec::new();
        self.state.load_more(&mut fx);
        self.record("点击「下一批」", fx);
    }

    /// 点击「重测」（Quality 页）。
    pub fn click_reprobe(&mut self) {
        let mut fx = Vec::new();
        self.state.dispatch(Action::LoadMore, &mut fx);
        self.record("点击「重新测速」", fx);
    }

    /// 点击「排序」。
    pub fn click_sort(&mut self) {
        self.state.toggle_sort();
        self.record("点击「人数排序」", Vec::new());
    }

    // ------------------------------------------------------------ 后台回包

    /// 解析成功并立刻回传一轮探测结果。
    pub fn resolve_ok(&mut self, room: Room, cands: Vec<Candidate>, probes: Vec<Probe>) {
        let id = self.pending_resolve_id();
        let next = self.state.on_resolve(id, Ok((room, cands)));
        self.record("后台：解析成功", Vec::new());
        if let Some((epoch, _urls)) = next {
            self.state.on_probes(epoch, probes);
            self.record("后台：测速完成", Vec::new());
        }
    }

    /// 只回解析结果，测速结果留到之后逐条注入（模拟 GUI 的异步探测）。
    pub fn resolve_only(&mut self, room: Room, cands: Vec<Candidate>) -> u64 {
        let id = self.pending_resolve_id();
        let next = self.state.on_resolve(id, Ok((room, cands)));
        self.record("后台：解析成功（等待逐条测速）", Vec::new());
        next.map(|(epoch, _urls)| epoch)
            .expect("解析成功应该进入测速阶段")
    }

    /// 注入一条测速结果，返回状态机是否采用。
    pub fn probe_result(&mut self, epoch: u64, ix: usize, probe: Probe, initial: bool) -> bool {
        let applied = self.state.on_probe(epoch, ix, probe, initial);
        self.record(
            format!(
                "后台：第 {ix} 条测速结果（{}）",
                if applied { "采用" } else { "丢弃" }
            ),
            Vec::new(),
        );
        applied
    }

    pub fn resolve_err(&mut self, err: &str) {
        let id = self.pending_resolve_id();
        self.state.on_resolve(id, Err(err.to_string()));
        self.record(format!("后台：解析失败（{err}）"), Vec::new());
    }

    /// 用「过期」的 request id 回一个解析成功（模拟取消后迟到的结果）。
    pub fn resolve_ok_stale(&mut self, room: Room, cands: Vec<Candidate>) {
        let id = self.pending_resolve_id().wrapping_sub(1);
        self.state.on_resolve(id, Ok((room, cands)));
        self.record("后台：迟到的解析结果（应丢弃）", Vec::new());
    }

    pub fn reprobe_done(&mut self, probes: Vec<Probe>) {
        let epoch = self
            .effects
            .iter()
            .rev()
            .find_map(|e| match e {
                Effect::Reprobe { epoch, .. } => Some(*epoch),
                _ => None,
            })
            .expect("没有在途的 Reprobe");
        self.state.on_reprobed(epoch, probes);
        self.record("后台：重测完成", Vec::new());
    }

    /// 回一页找直播结果（用当前在途请求的 id）。
    pub fn page_ok(&mut self, page: Page) {
        let id = self.state.disc.request_id;
        let applied = self.state.on_page(id, Ok(page));
        self.record(
            format!(
                "后台：返回一页（{}）",
                if applied { "采用" } else { "丢弃" }
            ),
            Vec::new(),
        );
    }

    /// 用旧的 request id 回一页（模拟切分区后迟到的结果）。
    pub fn page_ok_stale(&mut self, page: Page) {
        let id = self.state.disc.request_id.wrapping_sub(1);
        let applied = self.state.on_page(id, Ok(page));
        self.record(
            format!(
                "后台：迟到的分页（{}）",
                if applied { "采用" } else { "丢弃" }
            ),
            Vec::new(),
        );
    }

    pub fn page_err(&mut self, err: &str) {
        let id = self.state.disc.request_id;
        self.state.on_page(id, Err(err.to_string()));
        self.record(format!("后台：分页失败（{err}）"), Vec::new());
    }

    /// 视图层成功创建了内嵌播放器：记历史 + 跳 Player。
    pub fn embedded_play_starts(&mut self) {
        let (rid, nick, title, quality) = self
            .effects
            .iter()
            .rev()
            .find_map(|e| match e {
                Effect::Play {
                    rid,
                    nick,
                    room_title,
                    quality,
                    ..
                } => Some((
                    rid.clone(),
                    nick.clone(),
                    room_title.clone(),
                    quality.clone(),
                )),
                _ => None,
            })
            .expect("没有在途的 Play 效果");
        self.state.record_play(&rid, &nick, &title);
        self.state.on_play_started(&quality);
        self.record("视图：内嵌播放器已启动", Vec::new());
    }

    /// 视图层没有 libmpv，回退系统 mpv，并给它一个退出码。
    pub fn external_play_ends(&mut self, ok: bool) {
        let (rid, nick, title) = self
            .effects
            .iter()
            .rev()
            .find_map(|e| match e {
                Effect::Play {
                    rid,
                    nick,
                    room_title,
                    ..
                } => Some((rid.clone(), nick.clone(), room_title.clone())),
                _ => None,
            })
            .expect("没有在途的 Play 效果");
        self.state.on_play_unavailable("测试：没有 libmpv");
        self.state.on_external_exit(ok, &rid, &nick, &title);
        self.record(
            format!("视图：系统 mpv 退出（{}）", if ok { "0" } else { "非 0" }),
            Vec::new(),
        );
    }

    // ------------------------------------------------------------ 断言

    pub fn page(&self) -> String {
        self.state.page().to_string()
    }

    pub fn want(&self, cond: bool, what: &str) {
        if !cond {
            panic!("{what}\n\n{}", self.trace());
        }
    }

    pub fn want_screen(&self, screen: Screen) {
        self.want(
            self.state.screen == screen,
            &format!(
                "页面应该是 {}，实际是 {}",
                screen.name(),
                self.state.screen.name()
            ),
        );
    }

    /// 当前画面（文本模型）里必须出现某个片段。
    pub fn want_page(&self, needle: &str) {
        let page = self.page();
        self.want(page.contains(needle), &format!("画面上找不到 {needle:?}"));
    }

    pub fn want_not_page(&self, needle: &str) {
        let page = self.page();
        self.want(
            !page.contains(needle),
            &format!("画面上不该出现 {needle:?}"),
        );
    }

    /// 最后一步产生的副作用。
    pub fn last_effects(&self) -> &[Effect] {
        self.steps
            .last()
            .map(|s| s.effects.as_slice())
            .unwrap_or(&[])
    }

    pub fn last_effect(&self) -> Option<&Effect> {
        self.last_effects().last()
    }

    /// 明确接受某条「已知问题」，finish 时不再报错。
    pub fn allow(&mut self, needle: &str) {
        self.allowed.push(needle.to_string());
    }

    /// 收尾：有任何未被接受的状态不变量破坏就把整条 trace 打出来。
    pub fn finish(self) {
        let violations: Vec<(usize, String, String)> = self
            .steps
            .iter()
            .flat_map(|s| {
                s.violations
                    .iter()
                    .map(move |v| (s.n, s.action.clone(), v.clone()))
            })
            .filter(|(_, _, v)| !self.allowed.iter().any(|a| v.contains(a)))
            .collect();

        if !violations.is_empty() {
            let mut msg = String::from("状态不变量被破坏：\n");
            for (n, action, v) in &violations {
                msg.push_str(&format!("  - 第 {n} 步「{action}」：{v}\n"));
            }
            msg.push('\n');
            msg.push_str(&self.trace());
            panic!("{msg}");
        }

        if std::env::var("DY_SIM_TRACE").is_ok() {
            eprintln!("{}", self.trace());
        }
    }

    pub fn trace(&self) -> String {
        let mut out = String::from("用户模拟追踪（GUI 状态机）\n");
        for s in &self.steps {
            out.push_str(&format!("{:>3}. {:<28} → {}\n", s.n, s.action, s.screen));
            if !s.effects.is_empty() {
                out.push_str(&format!("     effects: {}\n", summarize(&s.effects)));
            }
            for line in s.page.lines() {
                out.push_str(&format!("     | {line}\n"));
            }
            for v in &s.violations {
                out.push_str(&format!("     !! {v}\n"));
            }
        }
        out
    }

    // ------------------------------------------------------------ 内部

    fn pending_resolve_id(&self) -> u64 {
        self.effects
            .iter()
            .rev()
            .find_map(|e| match e {
                Effect::Resolve { request_id, .. } => Some(*request_id),
                _ => None,
            })
            .expect("没有在途的 Resolve")
    }

    fn record(&mut self, action: impl Into<String>, fx: Vec<Effect>) {
        let page = self.state.page().to_string();
        let violations = self.invariants();
        self.effects.extend(fx.iter().cloned());
        self.steps.push(Step {
            n: self.steps.len() + 1,
            action: action.into(),
            screen: self.state.screen.name().to_string(),
            effects: fx,
            page,
            violations,
        });
    }

    /// 每一步之后都检查的「界面应该自洽」规则。
    fn invariants(&self) -> Vec<String> {
        let st = &self.state;
        let mut v = Vec::new();

        if st.screen == Screen::Quality {
            if st.room.is_none() {
                v.push("Quality 页没有 room".into());
            }
            if st.cands.is_empty() {
                v.push("Quality 页没有候选".into());
            }
        }
        if st.screen == Screen::Loading && !st.cands.is_empty() {
            v.push("Loading 页还留着上一轮的候选".into());
        }
        if !st.cands.is_empty() && st.sel >= st.cands.len() {
            v.push(format!(
                "候选光标越界：sel={} len={}",
                st.sel,
                st.cands.len()
            ));
        }
        if st.cands.is_empty() && st.sel != 0 {
            v.push(format!("没有候选时 sel 应为 0，实际 {}", st.sel));
        }
        if st.disc.sel >= discover::CATEGORIES.len() {
            v.push(format!("分区下标越界：{}", st.disc.sel));
        }
        if st.disc.sub > discover::GAME_SUBS.len() {
            v.push(format!("游戏子分区越界：{}", st.disc.sub));
        }
        match st.disc.cursor {
            Some(i) if i >= st.disc.rooms.len() => v.push(format!(
                "房间光标越界：cursor={i} len={}",
                st.disc.rooms.len()
            )),
            None if !st.disc.rooms.is_empty() => v.push("有房间但 cursor 是 None".into()),
            _ => {}
        }
        if st.screen == Screen::Discover && st.disc.loaded_key.is_none() {
            v.push("Discover 页不知道自己在哪个分区".into());
        }
        v
    }
}

impl Drop for Sim {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.history_path);
        let _ = std::fs::remove_file(self.history_path.with_extension("tmp"));
    }
}

fn summarize(fx: &[Effect]) -> String {
    fx.iter()
        .map(|e| match e {
            Effect::CancelResolve => "CancelResolve".to_string(),
            Effect::CancelDiscover => "CancelDiscover".to_string(),
            Effect::Resolve { rid, .. } => format!("Resolve({rid})"),
            Effect::Reprobe { urls, .. } => format!("Reprobe({} 条)", urls.len()),
            Effect::FetchPage {
                key,
                offset,
                append,
                fresh,
                ..
            } => format!(
                "FetchPage({key} offset={offset}{}{})",
                if *append { " append" } else { "" },
                if *fresh { " fresh" } else { "" }
            ),
            Effect::Play { quality, .. } => format!("Play({quality})"),
            Effect::TogglePause => "TogglePause".to_string(),
            Effect::ReloadPlayer => "ReloadPlayer".to_string(),
            Effect::LeavePlayer => "LeavePlayer".to_string(),
            Effect::SeekBy(seconds) => format!("SeekBy({seconds:+.0}s)"),
            Effect::VolumeBy(delta) => format!("VolumeBy({delta:+.0})"),
            Effect::ToggleMute => "ToggleMute".to_string(),
            Effect::ToggleDanmaku => "ToggleDanmaku".to_string(),
            Effect::SetInput(s) => format!("SetInput({s})"),
            Effect::FocusInput => "FocusInput".to_string(),
            Effect::FocusRoot => "FocusRoot".to_string(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

// ---------------------------------------------------------------- 测试数据

pub fn room() -> Room {
    Room {
        rid: "456497901213".into(),
        nick: "主播杨树".into(),
        title: "全新3D僵尸毁灭工程".into(),
        online: "3000+".into(),
        status: 2,
        id_str: "7690183442860198697".into(),
        cookie: String::new(),
    }
}

pub fn probe_ok(code: u16, ms: u128) -> Probe {
    Probe {
        done: true,
        code,
        ms,
    }
}

pub fn probe_fail(code: u16) -> Probe {
    Probe {
        done: true,
        code,
        ms: 30,
    }
}

pub fn cand(quality: &str, res: &str, fps: u32, proto: Proto) -> Candidate {
    Candidate {
        quality: quality.into(),
        name: String::new(),
        res: res.into(),
        fps,
        proto,
        url: format!("https://pull.example/{quality}.flv?sign=abc"),
        probe: Probe::PENDING,
    }
}

/// 三档标准候选（原画 / 蓝光 / 标清）。
pub fn three_cands() -> Vec<Candidate> {
    vec![
        cand("origin", "1920x1080", 60, Proto::Flv),
        cand("FULL_HD1", "1920x1080", 30, Proto::Hls),
        cand("SD2", "1280x720", 0, Proto::Flv),
    ]
}

pub fn card(rid: &str, nick: &str, title: &str, viewers: u64) -> RoomCard {
    RoomCard {
        rid: rid.into(),
        nick: nick.into(),
        title: title.into(),
        online: viewers.to_string(),
        viewers,
    }
}

pub fn page(rooms: Vec<RoomCard>, next_offset: usize, exhausted: bool) -> Page {
    Page {
        rooms,
        next_offset,
        exhausted,
        fallback: false,
    }
}

/// 两个房间：A（1 万人在线）、B（368 人），默认降序时 A 在前。
pub fn two_rooms() -> Vec<RoomCard> {
    vec![
        card("40132179559", "玫玫小张帝", "到美之声", 10_000),
        card("544590831076", "乱斗教授", "上分教学", 368),
    ]
}
