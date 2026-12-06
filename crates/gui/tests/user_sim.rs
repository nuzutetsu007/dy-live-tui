//! 用户模拟测试（GUI 状态机）：每个输入 / 点击 / 按键之后，
//! 断言页面跳转、状态字段和画面模型。
//!
//! 想看完整 trace：`DY_SIM_TRACE=1 cargo test -p dy-live-gui --test user_sim -- --nocapture`

mod common;

use common::*;
use dy_live_core::discover;
use dy_live_gui::state::{Action, Effect, Screen};

// ---------------------------------------------------------------- 小工具

fn fetch_page(fx: &[Effect]) -> (&str, &str, &str, usize, bool, bool) {
    fx.iter()
        .find_map(|e| match e {
            Effect::FetchPage {
                key,
                id,
                ptype,
                offset,
                append,
                fresh,
                ..
            } => Some((key.as_str(), *id, *ptype, *offset, *append, *fresh)),
            _ => None,
        })
        .expect("这一步应该发出 FetchPage")
}

fn resolve_rid(fx: &[Effect]) -> &str {
    fx.iter()
        .find_map(|e| match e {
            Effect::Resolve { rid, .. } => Some(rid.as_str()),
            _ => None,
        })
        .expect("这一步应该发出 Resolve")
}

fn play_quality(fx: &[Effect]) -> String {
    fx.iter()
        .find_map(|e| match e {
            Effect::Play { quality, .. } => Some(quality.clone()),
            _ => None,
        })
        .expect("这一步应该发出 Play")
}

fn has_cancel_resolve(fx: &[Effect]) -> bool {
    fx.iter().any(|e| matches!(e, Effect::CancelResolve))
}

fn rids(sim: &Sim) -> Vec<String> {
    sim.state.disc.rooms.iter().map(|r| r.rid.clone()).collect()
}

// ---------------------------------------------------------------- 输入页

#[test]
fn home_boots_with_empty_history() {
    let sim = Sim::new();
    sim.want_screen(Screen::Home);
    sim.want_page("history = 0 条（空）");
    sim.want_page("status = 输入房间号，或去「找直播」挑一个");
    sim.want(!sim.page().contains("error"), "启动时不该有错误");
    sim.finish();
}

#[test]
fn typing_appends_each_character() {
    let mut sim = Sim::new();
    sim.type_text("456");
    sim.want(sim.state.input == "456", "输入框应该累积字符");
    sim.want_page("input  = 456");
    sim.finish();
}

#[test]
fn backspace_and_clear() {
    let mut sim = Sim::new();
    sim.type_text("456");
    sim.backspace();
    sim.want(sim.state.input == "45", "退格应该删掉最后一个字符");
    sim.clear_input();
    sim.want(sim.state.input.is_empty(), "清空后输入框应为空");
    sim.want_not_page("input  = ");
    sim.finish();
}

#[test]
fn invalid_input_stays_home_with_error() {
    let mut sim = Sim::new();
    sim.type_text("abc");
    sim.submit();
    sim.want_screen(Screen::Home);
    sim.want(
        sim.state.error.as_deref().unwrap_or("").contains("房间号"),
        "非法输入应该给出房间号提示",
    );
    sim.want_page("error  = 房间号或链接不对");
    sim.want(
        !sim.last_effects()
            .iter()
            .any(|e| matches!(e, Effect::Resolve { .. })),
        "非法输入不该发解析请求",
    );
    sim.finish();
}

#[test]
fn url_is_normalized_before_resolving() {
    let mut sim = Sim::new();
    sim.type_text("https://live.douyin.com/456497901213");
    sim.submit();
    sim.want_screen(Screen::Loading);
    sim.want(
        resolve_rid(sim.last_effects()) == "456497901213",
        "应该取出房间号",
    );
    sim.want_page("解析直播间 456497901213 …");
    sim.finish();
}

#[test]
fn valid_rid_enter_goes_loading() {
    let mut sim = Sim::new();
    sim.type_text("456497901213");
    sim.submit();
    sim.want_screen(Screen::Loading);
    sim.want_page("screen = Loading");
    sim.want_page("status = 解析直播间 456497901213 …");
    sim.finish();
}

#[test]
fn resolve_ok_lands_on_quality_then_probes_fill_in() {
    let mut sim = Sim::new();
    sim.type_text("456497901213");
    sim.submit();
    sim.resolve_ok(
        room(),
        three_cands(),
        vec![probe_ok(200, 12), probe_ok(206, 30), probe_fail(403)],
    );
    sim.want_screen(Screen::Quality);
    sim.want_page("room = 主播杨树 · 全新3D僵尸毁灭工程（在线 3000+）");
    sim.want_page(">0  origin 原画  1920x1080@60  FLV  可用 200  12 ms");
    sim.want_page(" 1  FULL_HD1 蓝光  1920x1080@30  HLS  可用 206  30 ms");
    sim.want_page(" 2  SD2 标清  1280x720  FLV  失败 403  30 ms");
    sim.want(!sim.page().contains("探测中…"), "结果回来后不该还在探测");
    sim.finish();
}

#[test]
fn open_probes_fill_rows_one_by_one() {
    let mut sim = Sim::new();
    sim.type_text("456497901213");
    sim.submit();
    let epoch = sim.resolve_only(room(), three_cands());
    sim.want_screen(Screen::Quality);
    sim.want_page("status = 解析完成，正在测连通…");
    sim.want_page(" 1  FULL_HD1 蓝光  1920x1080@30  HLS  探测中…");

    // 第一条先回来：只更新这一行，其它还在探测。
    let applied = sim.probe_result(epoch, 0, probe_ok(200, 12), true);
    sim.want(applied, "首轮结果应该被采用");
    sim.want_page(">0  origin 原画  1920x1080@60  FLV  可用 200  12 ms");
    sim.want_page(" 1  FULL_HD1 蓝光  1920x1080@30  HLS  探测中…");
    sim.want_page("status = 解析完成，正在测连通…");

    // 全部回来才切到「测速完成」。
    sim.probe_result(epoch, 1, probe_fail(403), true);
    sim.probe_result(epoch, 2, probe_ok(206, 30), true);
    sim.want_page("status = 测速完成，选一档播放");
    sim.want(!sim.page().contains("探测中…"), "所有行都该有结果");
    sim.finish();
}

#[test]
fn stale_probe_result_is_dropped() {
    let mut sim = Sim::new();
    sim.type_text("456497901213");
    sim.submit();
    let epoch = sim.resolve_only(room(), three_cands());
    sim.escape(); // 回首页会作废这一轮测速
    let applied = sim.probe_result(epoch, 1, probe_ok(200, 5), true);
    sim.want(!applied, "过期 epoch 的测速结果必须丢弃");
    sim.want(!sim.state.cands[1].probe.done, "过期结果不该写进状态");
    sim.finish();
}

#[test]
fn resolve_failure_returns_home_with_error() {
    let mut sim = Sim::new();
    sim.type_text("456497901213");
    sim.submit();
    sim.resolve_err("直播间不存在");
    sim.want_screen(Screen::Home);
    sim.want_page("status = 解析失败");
    sim.want_page("error  = 直播间不存在");
    sim.finish();
}

#[test]
fn leaving_loading_drops_late_resolve_result() {
    let mut sim = Sim::new();
    sim.type_text("456497901213");
    sim.submit();
    sim.escape();
    sim.want_screen(Screen::Home);
    sim.want(
        has_cancel_resolve(sim.last_effects()),
        "离开解析页要取消任务",
    );

    // 迟到的解析结果不能把用户又弹回 Quality
    sim.resolve_ok_stale(room(), three_cands());
    sim.want_screen(Screen::Home);
    sim.want(sim.state.cands.is_empty(), "迟到的候选不该被采用");
    sim.want_page("screen = Home");
    sim.finish();
}

#[test]
fn tab_during_loading_cancels_resolve() {
    let mut sim = Sim::new();
    sim.type_text("456497901213");
    sim.submit();
    sim.tab();
    sim.want_screen(Screen::Discover);
    sim.want(has_cancel_resolve(sim.last_effects()), "切页要取消解析任务");
    sim.resolve_ok_stale(room(), three_cands());
    sim.want_screen(Screen::Discover);
    sim.finish();
}

// ---------------------------------------------------------------- 清晰度页

/// 进到 Quality 页的标准流程。
fn on_quality() -> Sim {
    let mut sim = Sim::new();
    sim.type_text("456497901213");
    sim.submit();
    sim.resolve_ok(
        room(),
        three_cands(),
        vec![probe_ok(200, 12), probe_ok(206, 30), probe_fail(403)],
    );
    sim
}

#[test]
fn quality_selection_wraps_like_tui() {
    let mut sim = on_quality();
    sim.up();
    sim.want(sim.state.sel == 2, "第一条再按 ↑ 回绕到最后一条");
    sim.down();
    sim.want(sim.state.sel == 0, "最后一条再按 ↓ 回绕到第一条");
    sim.down();
    sim.want(sim.state.sel == 1, "↓ 应该到第二条");
    sim.down();
    sim.down();
    sim.want(sim.state.sel == 0, "三条列表转一圈回到第一条");
    sim.want_page(">0  origin 原画");
    sim.finish();
}

#[test]
fn quality_g_and_shift_g_jump_to_edges() {
    let mut sim = on_quality();
    sim.press(Action::MoveLast, "G");
    sim.want(sim.state.sel == 2, "G 应该跳到最后一条");
    sim.press(Action::MoveFirst, "g");
    sim.want(sim.state.sel == 0, "g 应该回到第一条");
    sim.want_page(">0  origin 原画");
    sim.finish();
}

#[test]
fn quality_refuses_dead_link_until_force() {
    let mut sim = on_quality();
    sim.press(Action::MoveLast, "G"); // 第三条探测失败
    sim.enter();
    sim.want(
        !sim.last_effects()
            .iter()
            .any(|e| matches!(e, Effect::Play { .. })),
        "探测失败的档位不能直接播",
    );
    sim.want_page("按 f 强制播放");
    sim.press(Action::ForcePlay, "f");
    sim.want(
        play_quality(sim.last_effects()) == "SD2 标清",
        "f 跳过探测强制播放",
    );
    sim.finish();
}

#[test]
fn quality_p_reprobes_and_r_reparses() {
    let mut sim = on_quality();
    sim.press(Action::LoadMore, "p 重测");
    sim.want(
        sim.last_effects()
            .iter()
            .any(|e| matches!(e, Effect::Reprobe { .. })),
        "p 应该重新测速",
    );
    sim.want_page("探测中…");
    sim.press(Action::Reload, "r 重解析");
    sim.want_screen(Screen::Loading);
    sim.want(
        resolve_rid(sim.last_effects()) == "456497901213",
        "r 应该重新解析同一间房",
    );
    sim.finish();
}

#[test]
fn quality_enter_emits_play_and_player_screen() {
    let mut sim = on_quality();
    sim.down(); // 蓝光
    sim.enter();
    sim.want(
        play_quality(sim.last_effects()) == "FULL_HD1 蓝光",
        "应该播放当前选中的档位",
    );
    sim.want_screen(Screen::Quality); // 播放器还没建好，页面先不动

    sim.embedded_play_starts();
    sim.want_screen(Screen::Player);
    sim.want_page("status = 内嵌播放 · FULL_HD1 蓝光");
    sim.want(
        sim.state.history.entries().len() == 1,
        "内嵌播放成功要记历史",
    );
    sim.finish();
}

#[test]
fn p_only_reprobes_on_quality_page() {
    let mut sim = on_quality();
    sim.escape();
    sim.want_screen(Screen::Home);
    sim.press(Action::LoadMore, "p 重测");
    sim.want(
        !sim.last_effects()
            .iter()
            .any(|e| matches!(e, Effect::Reprobe { .. })),
        "首页按 p 不该偷偷重测上一轮的候选",
    );
    sim.want_screen(Screen::Home);
    sim.finish();
}

#[test]
fn quality_reprobe_and_results() {
    let mut sim = on_quality();
    sim.click_reprobe();
    sim.want_page("status = 重新测连通…");
    sim.want(
        sim.last_effects()
            .iter()
            .any(|e| matches!(e, Effect::Reprobe { .. })),
        "重测应该发出 Reprobe",
    );
    sim.reprobe_done(vec![probe_fail(500), probe_ok(200, 8), probe_ok(200, 9)]);
    sim.want_page("status = 测速完成");
    sim.want_page(">0  origin 原画  1920x1080@60  FLV  失败 500");
    sim.finish();
}

#[test]
fn quality_reload_resolves_again() {
    let mut sim = on_quality();
    sim.shift_r();
    sim.want_screen(Screen::Loading);
    sim.want(
        resolve_rid(sim.last_effects()) == "456497901213",
        "要重新解析同一间房",
    );
    sim.finish();
}

#[test]
fn leaving_quality_stops_late_probe_results() {
    let mut sim = on_quality();
    sim.click_reprobe();
    sim.escape();
    sim.want_screen(Screen::Home);
    sim.reprobe_done(vec![probe_fail(500), probe_fail(500), probe_fail(500)]);
    sim.want(
        !sim.state.cands[0].probe.done,
        "离开页面后迟到的探测结果不该改状态",
    );
    sim.finish();
}

#[test]
fn external_mpv_records_history_only_on_success() {
    let mut sim = on_quality();
    sim.enter();
    sim.external_play_ends(true);
    sim.want(sim.state.history.entries().len() == 1, "退出码 0 要记历史");
    sim.want_page("status = mpv 已退出");

    sim.enter();
    sim.external_play_ends(false);
    sim.want(
        sim.state.history.entries().len() == 1,
        "非 0 退出不该记历史",
    );
    sim.want_page("status = mpv 退出码非 0");
    sim.finish();
}

#[test]
fn empty_candidate_list_does_not_panic() {
    let mut sim = Sim::new();
    sim.allow("Quality 页没有候选");
    sim.type_text("456497901213");
    sim.submit();
    sim.resolve_ok(room(), Vec::new(), Vec::new());
    sim.want_screen(Screen::Quality);
    sim.want_page("room = 主播杨树");
    sim.up();
    sim.down();
    sim.enter();
    sim.want(
        !sim.last_effects()
            .iter()
            .any(|e| matches!(e, Effect::Play { .. })),
        "没有候选时回车不该产生播放",
    );
    sim.finish();
}

// ---------------------------------------------------------------- 找直播

#[test]
fn tab_opens_discover_and_requests_first_page() {
    let mut sim = Sim::new();
    sim.tab();
    sim.want_screen(Screen::Discover);
    let (key, id, ptype, offset, append, fresh) = fetch_page(sim.last_effects());
    sim.want(
        (key, id, ptype, offset, append, fresh) == ("4_101", "101", "4", 0, false, false),
        "首次进入应该拉聊天分区第 0 页",
    );
    sim.want_page("tabs = ▸聊天 音乐 游戏 二次元 舞蹈 文化 生活 运动");
    sim.want_page("header = 聊天 · 加载中… · 人数 ↓");
    sim.want(sim.state.disc.loading, "请求在途时 loading 应为 true");
    sim.finish();
}

#[test]
fn first_page_sorts_by_viewers_and_selects_first() {
    let mut sim = Sim::new();
    sim.tab();
    sim.page_ok(page(two_rooms(), 15, false));
    sim.want_screen(Screen::Discover);
    sim.want(
        rids(&sim) == ["40132179559", "544590831076"],
        "默认人数降序",
    );
    sim.want(sim.state.disc.cursor == Some(0), "光标落在第一条");
    sim.want_page("header = 聊天 · 2 个房间 · 人数 ↓");
    sim.want_page(">1  玫玫小张帝  到美之声  10000");
    sim.want_page(" 2  乱斗教授  上分教学  368");
    sim.finish();
}

#[test]
fn clicking_category_requests_that_partition() {
    let mut sim = Sim::new();
    sim.tab();
    sim.click_category(2);
    let (key, id, ptype, ..) = fetch_page(sim.last_effects());
    sim.want(
        (key, id, ptype) == ("4_103", "103", "4"),
        "游戏分区要走 4_103",
    );
    sim.want_page("tabs = 聊天 音乐 ▸游戏 二次元 舞蹈 文化 生活 运动");
    sim.want_page("subs = ▸综合 三角洲行动 王者荣耀 无畏契约 英雄联盟 和平精英 QQ飞车端游 穿越火线 绝地求生 火影忍者手游");

    sim.click_category(3);
    sim.want(
        fetch_page(sim.last_effects()).0 == "4_104",
        "二次元要切到 4_104",
    );
    sim.finish();
}

#[test]
fn game_subpartition_switches_key_and_clamps() {
    let mut sim = Sim::new();
    sim.tab();
    sim.click_category(2);
    sim.click_sub(1);
    let (key, id, ptype, ..) = fetch_page(sim.last_effects());
    sim.want(
        (key, id, ptype) == ("4_103:1011032", "1011032", "1"),
        "三角洲子分区要带 partition id",
    );
    sim.want_page("subs = 综合 ▸三角洲行动 王者荣耀");

    sim.click_sub(99);
    sim.want(
        sim.state.disc.sub == discover::GAME_SUBS.len(),
        "子分区下标要夹住",
    );
    sim.finish();
}

#[test]
fn subpartition_click_is_noop_outside_game() {
    let mut sim = Sim::new();
    sim.tab();
    sim.click_sub(1);
    sim.want(sim.state.disc.sub == 0, "非游戏分区不该切子分区");
    sim.want(sim.last_effects().is_empty(), "不该发请求");
    sim.finish();
}

#[test]
fn discover_selection_clamps() {
    let mut sim = Sim::new();
    sim.tab();
    sim.page_ok(page(two_rooms(), 15, false));
    sim.up();
    sim.want(sim.state.disc.cursor == Some(0), "第一条再按 ↑ 不动");
    sim.down();
    sim.want(sim.state.disc.cursor == Some(1), "↓ 到第二条");
    sim.down();
    sim.want(sim.state.disc.cursor == Some(1), "最后一条夹住");
    sim.want_page(">2  乱斗教授");
    sim.finish();
}

#[test]
fn discover_vim_keys_switch_partition_and_sub() {
    let mut sim = Sim::new();
    sim.tab();
    sim.page_ok(page(two_rooms(), 15, false));

    sim.press(Action::MoveLast, "G");
    sim.want(sim.state.disc.cursor == Some(1), "G 跳到最后一个房间");
    sim.press(Action::MoveFirst, "g");
    sim.want(sim.state.disc.cursor == Some(0), "g 回到第一个房间");

    sim.press(Action::NextCategory, "l");
    sim.want(sim.state.disc.sel == 1, "l 切到下一个分区");
    sim.press(Action::PrevCategory, "h");
    sim.want(sim.state.disc.sel == 0, "h 回到上一个分区");
    sim.press(Action::PrevCategory, "h");
    sim.want(sim.state.disc.sel == 0, "第一个分区再按 h 不动");

    sim.click_category(2); // 游戏分区才有子分区
    sim.press(Action::NextSub, "]");
    sim.want(sim.state.disc.sub == 1, "] 切到下一个子分区");
    sim.press(Action::PrevSub, "[");
    sim.want(sim.state.disc.sub == 0, "[ 回到综合");
    sim.finish();
}

#[test]
fn sort_keeps_cursor_on_the_same_room() {
    let mut sim = Sim::new();
    sim.tab();
    sim.page_ok(page(two_rooms(), 15, false));
    sim.down(); // 选中 368 人的 B
    sim.want(sim.state.disc.cursor == Some(1), "先选中第二条");
    sim.click_sort();
    sim.want(
        rids(&sim) == ["544590831076", "40132179559"],
        "升序后小主播在前",
    );
    sim.want(
        sim.state.disc.cursor == Some(0),
        "光标应该跟着同一间房移动，而不是留在原下标",
    );
    sim.want_page("header = 聊天 · 2 个房间 · 人数 ↑");
    sim.want_page(">1  乱斗教授");
    sim.finish();
}

#[test]
fn next_page_appends_and_dedupes() {
    let mut sim = Sim::new();
    sim.tab();
    sim.page_ok(page(vec![card("1", "A", "a", 100)], 15, false));

    sim.click_more();
    let (key, _, _, offset, append, fresh) = fetch_page(sim.last_effects());
    sim.want(
        (key, offset, append, fresh) == ("4_101", 15, true, false),
        "「下一批」要带 offset=15 且 append",
    );

    sim.page_ok(page(
        vec![card("1", "A", "a", 100), card("2", "B", "b", 50)],
        30,
        false,
    ));
    sim.want(rids(&sim) == ["1", "2"], "重复房间号应该被丢掉");
    sim.want_page("（去重后）");
    sim.want(sim.state.disc.offset == 30, "offset 要更新");
    sim.finish();
}

#[test]
fn next_page_is_ignored_while_loading() {
    let mut sim = Sim::new();
    sim.tab();
    sim.want(sim.state.disc.loading, "首屏在加载");
    sim.click_more();
    sim.want(sim.last_effects().is_empty(), "加载中不该再发请求");
    sim.finish();
}

#[test]
fn exhausted_partition_blocks_next_page() {
    let mut sim = Sim::new();
    sim.tab();
    sim.page_ok(page(vec![card("1", "A", "a", 1)], 15, true));
    sim.click_more();
    sim.want(sim.last_effects().is_empty(), "已看完不该再请求");
    sim.want_page("status = 「聊天」已看完（1 个）");
    sim.finish();
}

#[test]
fn fallback_hot_list_blocks_next_page() {
    let mut sim = Sim::new();
    sim.tab();
    let mut p = page(vec![card("1", "A", "a", 1)], 15, false);
    p.fallback = true;
    sim.page_ok(p);
    sim.click_more();
    sim.want(sim.last_effects().is_empty(), "热榜回退不能翻页");
    sim.want_page("status = 「聊天」当前是热榜回退数据，不能翻页");
    sim.finish();
}

#[test]
fn enter_on_room_opens_it() {
    let mut sim = Sim::new();
    sim.tab();
    sim.page_ok(page(two_rooms(), 15, false));
    sim.enter();
    sim.want_screen(Screen::Loading);
    sim.want(sim.state.input == "40132179559", "房间号要写进输入框");
    sim.want(
        sim.last_effects()
            .iter()
            .any(|e| matches!(e, Effect::SetInput(s) if s == "40132179559")),
        "要用 SetInput 同步给输入框组件",
    );
    sim.want(
        resolve_rid(sim.last_effects()) == "40132179559",
        "并直接解析",
    );
    sim.finish();
}

#[test]
fn leaving_discover_clears_loading_and_late_page() {
    let mut sim = Sim::new();
    sim.tab();
    sim.escape();
    sim.want_screen(Screen::Home);
    sim.want(!sim.state.disc.loading, "离开后 loading 应该复位");
    sim.page_ok_stale(page(two_rooms(), 15, false));
    sim.want(sim.state.disc.rooms.is_empty(), "迟到的一页不该落进列表");
    sim.finish();
}

#[test]
fn reopening_discover_does_not_stick_on_loading() {
    let mut sim = Sim::new();
    sim.tab();
    sim.page_ok(page(two_rooms(), 15, false));
    sim.click_more(); // 翻页请求在途
    sim.want(sim.state.disc.loading, "翻页请求在途");
    sim.escape();
    sim.tab(); // 立刻回来
    sim.want_screen(Screen::Discover);
    sim.want(
        !sim.state.disc.loading,
        "回到找直播页时不该永远停在「加载中…」",
    );
    sim.want_page("header = 聊天 · 2 个房间 · 人数 ↓");
    sim.click_more();
    sim.want(
        fetch_page(sim.last_effects()).3 == 15,
        "恢复后「下一批」应该继续从 offset 15 拉",
    );
    sim.finish();
}

#[test]
fn switching_category_drops_old_page() {
    let mut sim = Sim::new();
    sim.tab();
    sim.want(sim.state.disc.loading, "聊天分区在加载");
    sim.click_category(1);
    sim.want(
        fetch_page(sim.last_effects()).0 == "4_102",
        "应该去拉音乐分区",
    );
    sim.page_ok_stale(page(two_rooms(), 15, false));
    sim.want(
        sim.state.disc.rooms.is_empty(),
        "旧分区的结果不能出现在新分区里",
    );
    sim.want(sim.state.disc.loading, "新分区的请求还在途");
    sim.finish();
}

#[test]
fn page_error_is_shown_and_loading_resets() {
    let mut sim = Sim::new();
    sim.tab();
    sim.page_err("被风控了");
    sim.want(!sim.state.disc.loading, "失败后 loading 要复位");
    sim.want_page("status = 拉取失败：被风控了");
    sim.want_page("被风控了");
    sim.finish();
}

#[test]
fn refresh_clears_previous_rooms() {
    let mut sim = Sim::new();
    sim.tab();
    sim.page_ok(page(two_rooms(), 15, false));
    sim.click_refresh();
    sim.want(sim.state.disc.rooms.is_empty(), "刷新立刻清空旧列表");
    sim.want_page("header = 聊天 · 加载中…");
    let (_, _, _, offset, append, _) = fetch_page(sim.last_effects());
    sim.want((offset, append) == (0, false), "刷新要从第 0 页覆盖拉");
    sim.finish();
}

// ---------------------------------------------------------------- 历史

#[test]
fn home_down_enters_history_nav_and_selects_latest() {
    let mut sim = Sim::with_history(&[("333", "主播C", "标题C"), ("222", "主播B", "标题B")]);
    sim.down();
    sim.want(sim.state.hist_nav, "↓ 应该进入历史导航");
    sim.want(sim.state.hist_sel == Some(0), "第一次落在最新一条");
    sim.want(sim.state.input == "222", "选中即填入房间号");
    sim.want(
        sim.last_effects()
            .iter()
            .any(|e| matches!(e, Effect::SetInput(text) if text == "222")),
        "导航选中要同步给输入框",
    );
    sim.want(
        sim.last_effects()
            .iter()
            .any(|e| matches!(e, Effect::FocusRoot)),
        "导航时焦点要交给根视图，否则 j/k 会被输入框吃掉",
    );

    sim.down();
    sim.want(sim.state.hist_sel == Some(1), "继续 ↓ 到第二条");
    sim.up();
    sim.want(sim.state.hist_sel == Some(0), "↑ 回到第一条");
    sim.want(sim.state.input == "222", "输入框跟着选中项走");
    sim.finish();
}

#[test]
fn history_vim_keys_jump_mark_and_delete_all() {
    let mut sim = Sim::with_history(&[
        ("333", "主播C", "标题C"),
        ("222", "主播B", "标题B"),
        ("111", "主播A", "标题A"),
    ]);
    sim.down();
    sim.press(Action::MoveLast, "G");
    sim.want(sim.state.hist_sel == Some(2), "G 跳到最旧一条");
    sim.press(Action::MoveFirst, "g");
    sim.want(sim.state.hist_sel == Some(0), "g 回到最新一条");

    sim.press(Action::HistoryToggleMark, "x");
    sim.want(sim.state.hist_marked.contains("111"), "x 标记当前行");
    sim.press(Action::HistoryToggleMark, "x");
    sim.want(sim.state.hist_marked.is_empty(), "再按 x 取消标记");

    sim.press(Action::HistoryMarkAll, "V");
    sim.want(sim.state.hist_marked.len() == 3, "V 全选");
    sim.press(Action::HistoryDelete, "d");
    sim.want(sim.state.size_of_history() == 0, "d 删掉所有标记行");
    sim.want(!sim.state.hist_nav, "删空后自动退出导航");
    sim.want(
        sim.last_effects()
            .iter()
            .any(|e| matches!(e, Effect::FocusInput)),
        "删空后焦点回输入框",
    );
    sim.finish();
}

#[test]
fn history_delete_current_row_keeps_input_valid() {
    let mut sim = Sim::with_history(&[("333", "主播C", "标题C"), ("222", "主播B", "标题B")]);
    sim.down();
    sim.press(Action::HistoryDelete, "d");
    sim.want(sim.state.size_of_history() == 1, "没标记就删当前行");
    sim.want(sim.state.input == "333", "输入框换成删除后同位置的房间号");
    sim.want(sim.state.hist_sel == Some(0), "光标停在留下的那行");
    sim.want(sim.state.hist_nav, "还有记录就继续导航");
    sim.want(
        sim.last_effects()
            .iter()
            .any(|e| matches!(e, Effect::SetInput(text) if text == "333")),
        "替换输入框要走 SetInput",
    );
    sim.finish();
}

#[test]
fn history_enter_opens_selected_room() {
    let mut sim = Sim::with_history(&[("333", "主播C", "标题C"), ("222", "主播B", "标题B")]);
    sim.down();
    sim.enter();
    sim.want_screen(Screen::Loading);
    sim.want(
        resolve_rid(sim.last_effects()) == "222",
        "回车打开选中的历史",
    );
    sim.want(!sim.state.hist_nav, "打开后退出导航");
    sim.finish();
}

#[test]
fn history_escape_returns_to_input() {
    let mut sim = Sim::with_history(&[("333", "主播C", "标题C")]);
    sim.down();
    sim.press(Action::HistoryExit, "Esc");
    sim.want(!sim.state.hist_nav, "Esc 退出历史导航");
    sim.want(
        sim.last_effects()
            .iter()
            .any(|e| matches!(e, Effect::FocusInput)),
        "退出导航后焦点回输入框",
    );
    sim.finish();
}

#[test]
fn history_rows_and_delete_button() {
    let sim = Sim::with_history(&[("333", "主播C", "标题C"), ("222", "主播B", "标题B")]);
    sim.want_page("history = 2 条");
    // History::add 把最新的放在最前面
    sim.want_page("[0] 主播B  222  标题B");
    sim.want_page("[1] 主播C  333  标题C");
    sim.want(
        sim.state.input.is_empty(),
        "测试里不预填输入框（预填是视图层职责）",
    );
    sim.finish();
}

#[test]
fn history_view_model_follows_deletion() {
    let mut sim = Sim::with_history(&[("333", "主播C", "标题C"), ("222", "主播B", "标题B")]);
    let removed = sim.state.history.remove("333");
    sim.want(removed, "删除应该成功");
    sim.want_page("history = 1 条");
    sim.want_not_page("主播C");
    sim.finish();
}

// ---------------------------------------------------------------- 页面模型

#[test]
fn page_model_tracks_every_screen() {
    let mut sim = Sim::new();
    sim.want_page("screen = Home");

    sim.type_text("456497901213");
    sim.submit();
    sim.want_page("screen = Loading");

    sim.resolve_ok(room(), three_cands(), vec![probe_ok(200, 1); 3]);
    sim.want_page("screen = Quality");

    sim.escape();
    sim.tab();
    sim.want_page("screen = Discover");

    sim.page_ok(page(two_rooms(), 15, false));
    sim.enter();
    sim.resolve_ok(room(), three_cands(), vec![probe_ok(200, 1); 3]);
    sim.enter();
    sim.embedded_play_starts();
    sim.want_page("screen = Player");
    sim.finish();
}

#[test]
fn every_action_keeps_selection_in_bounds() {
    let mut sim = Sim::new();
    sim.tab();
    sim.page_ok(page(two_rooms(), 15, false));
    for _ in 0..5 {
        sim.down();
        sim.up();
    }
    sim.click_sort();
    sim.click_sort();
    sim.click_more();
    sim.page_ok(page(vec![card("3", "C", "c", 5)], 45, false));
    sim.want_screen(Screen::Discover);
    sim.want(
        sim.state
            .disc
            .cursor
            .map(|i| i < sim.state.disc.rooms.len())
            .unwrap_or(true),
        "光标必须落在列表里",
    );
    sim.finish();
}

#[test]
fn escape_from_player_returns_to_quality_and_unloads() {
    let mut sim = on_quality();
    sim.enter();
    sim.embedded_play_starts();
    sim.want_screen(Screen::Player);
    sim.escape();
    sim.want_screen(Screen::Quality);
    sim.want(
        sim.last_effects()
            .iter()
            .any(|e| matches!(e, Effect::LeavePlayer)),
        "离开播放页要卸载播放器",
    );
    sim.finish();
}

#[test]
fn player_transport_keys_emit_expected_effects() {
    fn has(sim: &Sim, pred: impl Fn(&Effect) -> bool) -> bool {
        sim.last_effects().iter().any(pred)
    }

    let mut sim = on_quality();
    sim.enter();
    sim.embedded_play_starts();

    sim.press(Action::SeekBack, "j");
    sim.want(
        has(
            &sim,
            |e| matches!(e, Effect::SeekBy(s) if (*s + 10.0).abs() < 0.01),
        ),
        "播放页 j 应该后退 10 秒",
    );
    sim.press(Action::SeekForward, "l");
    sim.want(
        has(
            &sim,
            |e| matches!(e, Effect::SeekBy(s) if (*s - 10.0).abs() < 0.01),
        ),
        "播放页 l 应该前进 10 秒",
    );
    sim.press(Action::SeekBackSmall, "←");
    sim.want(
        has(
            &sim,
            |e| matches!(e, Effect::SeekBy(s) if (*s + 5.0).abs() < 0.01),
        ),
        "播放页 ← 应该后退 5 秒",
    );
    sim.press(Action::SeekForwardSmall, "→");
    sim.want(
        has(
            &sim,
            |e| matches!(e, Effect::SeekBy(s) if (*s - 5.0).abs() < 0.01),
        ),
        "播放页 → 应该前进 5 秒",
    );
    sim.press(Action::VolumeUp, "↑");
    sim.want(
        has(
            &sim,
            |e| matches!(e, Effect::VolumeBy(v) if (*v - 5.0).abs() < 0.01),
        ),
        "播放页 ↑ 应该提高音量",
    );
    sim.press(Action::VolumeDown, "↓");
    sim.want(
        has(
            &sim,
            |e| matches!(e, Effect::VolumeBy(v) if (*v + 5.0).abs() < 0.01),
        ),
        "播放页 ↓ 应该降低音量",
    );
    sim.press(Action::Mute, "m");
    sim.want(
        has(&sim, |e| matches!(e, Effect::ToggleMute)),
        "播放页 m 应该静音",
    );
    sim.press(Action::ToggleDanmaku, "c");
    sim.want(
        has(&sim, |e| matches!(e, Effect::ToggleDanmaku)),
        "播放页 c 应该开关弹幕",
    );
    sim.finish();
}

#[test]
fn transport_keys_are_ignored_outside_player() {
    let mut sim = Sim::new();
    for action in [
        Action::SeekBack,
        Action::SeekForward,
        Action::VolumeUp,
        Action::VolumeDown,
        Action::Mute,
        Action::ToggleDanmaku,
    ] {
        sim.press(action, "播放器快捷键");
        sim.want(
            sim.last_effects().is_empty(),
            "不在播放页时播放器快捷键应被忽略",
        );
    }
    sim.finish();
}

#[test]
fn player_keys_emit_control_effects() {
    let mut sim = on_quality();
    sim.enter();
    sim.embedded_play_starts();
    sim.enter();
    sim.want(
        sim.last_effects()
            .iter()
            .any(|e| matches!(e, Effect::TogglePause)),
        "播放页回车应该暂停/继续",
    );
    sim.shift_r();
    sim.want(
        sim.last_effects()
            .iter()
            .any(|e| matches!(e, Effect::ReloadPlayer)),
        "播放页 Shift-R 应该重连",
    );
    sim.finish();
}

#[test]
fn play_effect_carries_room_and_url() {
    let mut sim = on_quality();
    sim.press(Action::Play, "p");
    let (url, title, rid, nick, quality) = sim
        .last_effects()
        .iter()
        .find_map(|e| match e {
            Effect::Play {
                url,
                title,
                rid,
                nick,
                quality,
                ..
            } => Some((
                url.clone(),
                title.clone(),
                rid.clone(),
                nick.clone(),
                quality.clone(),
            )),
            _ => None,
        })
        .expect("应该有 Play");
    sim.want(rid == "456497901213", "Play 要带房间号");
    sim.want(nick == "主播杨树", "Play 要带主播名");
    sim.want(
        title == "主播杨树 · 全新3D僵尸毁灭工程",
        "Play 要带窗口标题",
    );
    sim.want(quality == "origin 原画", "Play 要带档位名");
    sim.want(url.contains("origin"), "Play 要带直链");
    sim.finish();
}

// ---------------------------------------------------------------- 边界

#[test]
fn enter_on_empty_discover_does_nothing() {
    let mut sim = Sim::new();
    sim.tab();
    sim.enter();
    sim.want_screen(Screen::Discover);
    sim.want(sim.last_effects().is_empty(), "列表为空时回车不该发请求");
    sim.finish();
}

#[test]
fn history_row_click_reopens_room() {
    let mut sim = Sim::with_history(&[("333", "主播C", "标题C")]);
    sim.state.set_input("333");
    sim.submit();
    sim.want_screen(Screen::Loading);
    sim.want(
        resolve_rid(sim.last_effects()) == "333",
        "点历史行应该解析那间房",
    );
    sim.finish();
}

#[test]
fn category_click_clamps_to_last() {
    let mut sim = Sim::new();
    sim.tab();
    sim.click_category(99);
    sim.want(
        sim.state.disc.sel == discover::CATEGORIES.len() - 1,
        "分区下标要夹到最后一项",
    );
    sim.want_page("▸运动");
    sim.finish();
}

#[test]
fn sort_with_empty_list_is_safe() {
    let mut sim = Sim::new();
    sim.tab();
    sim.click_sort();
    sim.want(sim.state.disc.rooms.is_empty(), "空列表排序不该造出数据");
    sim.want_page("header = 聊天 · 加载中… · 人数 ↑");
    sim.finish();
}

#[test]
fn returning_to_discover_uses_cached_partition() {
    let mut sim = Sim::new();
    sim.tab();
    sim.page_ok(page(two_rooms(), 15, false));
    sim.escape();
    sim.tab();
    sim.want_screen(Screen::Discover);
    sim.want(
        !sim.last_effects()
            .iter()
            .any(|e| matches!(e, Effect::FetchPage { .. })),
        "同分区回来应该直接复用列表，不重复请求",
    );
    sim.want_page("header = 聊天 · 2 个房间");
    sim.finish();
}

#[test]
fn p_inside_player_does_not_restart_playback() {
    let mut sim = on_quality();
    sim.enter();
    sim.embedded_play_starts();
    sim.p();
    sim.want_screen(Screen::Player);
    sim.want(
        !sim.last_effects()
            .iter()
            .any(|e| matches!(e, Effect::Play { .. })),
        "播放页按 p 不该再开一个新播放器",
    );
    sim.finish();
}
