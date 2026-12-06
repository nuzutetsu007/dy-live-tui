//! 真实 GUI 冒烟测试（Wayland + niri）。
//!
//! 这些用例会启动真正的 `dy-live-gui` 窗口、发键盘事件、截图并做像素断言。
//! 没有 Wayland 会话（例如无头 CI）时自动跳过，本机 `cargo test` 就会跑。
//!
//! 播放用本地 testsrc 视频（`DY_LIVE_AUTOPLAY`），不需要网络。

mod common;

use std::time::Duration;

use common::desktop::{test_video, App, Desktop};

/// 关掉窗口后复用同一段流程，避免每个用例重复写跳过逻辑。
fn with_app(envs: &[(&str, &str)], body: impl FnOnce(&mut App)) -> Result<(), String> {
    let desk = match Desktop::open() {
        Ok(desk) => desk,
        Err(reason) => {
            eprintln!("跳过 GUI 冒烟测试：{reason}");
            return Ok(());
        }
    };
    let mut app = desk.launch(envs)?;
    // 等窗口真正画完第一帧界面。
    app.wait_ms(700);
    body(&mut app);
    Ok(())
}

fn autoplay() -> Result<Vec<(&'static str, String)>, String> {
    let video = test_video().ok_or_else(|| "缺少 ffmpeg，无法生成测试视频".to_string())?;
    Ok(vec![(
        "DY_LIVE_AUTOPLAY",
        video.to_string_lossy().into_owned(),
    )])
}

fn env_refs<'a>(envs: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
    envs.iter().map(|(k, v)| (*k, v.as_str())).collect()
}

/// 窗口能打开，并且首页画出了真实内容（不是一整块黑）。
#[test]
fn window_opens_and_renders_home() {
    with_app(&[], |app| {
        let frame = app.screenshot().expect("截图失败");
        assert!(
            frame.distinct_colors() > 24,
            "首页颜色太少（{}），窗口可能没画出来。日志：{}",
            frame.distinct_colors(),
            app.log()
        );
        assert!(
            frame.bright_fraction(80) > 0.005,
            "首页几乎没有亮像素，可能只画了背景"
        );
        assert!(app.is_alive(), "窗口开着但进程已退出");
    })
    .unwrap_or_else(|e| panic!("{e}"));
}

/// 内嵌 libmpv 能解出画面并显示到 GPUI 窗口里。
#[test]
fn autoplay_renders_video_frames() {
    let envs = autoplay().unwrap_or_else(|e| {
        eprintln!("跳过：{e}");
        Vec::new()
    });
    if envs.is_empty() {
        return;
    }
    with_app(&env_refs(&envs), |app| {
        let frame = app
            .wait_for_video(Duration::from_secs(20))
            .expect("没等到视频画面");
        let video = frame.region_pct(5.0, 18.0, 90.0, 55.0);
        let colorful = video.colorful_fraction(40);
        common::desktop::assert_with_shot(
            app,
            colorful > 0.05,
            &format!("视频区域彩色占比太低：{colorful:.3}"),
        );
    })
    .unwrap_or_else(|e| panic!("{e}"));
}

/// 暂停后画面冻结，继续后重新变化。
#[test]
fn pause_freezes_video_and_resume_continues() {
    let envs = autoplay().unwrap_or_else(|e| {
        eprintln!("跳过：{e}");
        Vec::new()
    });
    if envs.is_empty() {
        return;
    }
    with_app(&env_refs(&envs), |app| {
        app.wait_for_video(Duration::from_secs(20))
            .expect("没等到视频画面");

        app.wait_ms(400);
        let a = app.screenshot().expect("截图失败");
        app.wait_ms(500);
        let b = app.screenshot().expect("截图失败");
        let playing_diff = a.mean_abs_diff(&b);
        common::desktop::assert_with_shot(
            app,
            playing_diff > 0.05,
            &format!("播放中两帧几乎相同（diff={playing_diff:.4}），画面可能没在动"),
        );

        app.key("Return");
        app.wait_ms(700);
        let c = app.screenshot().expect("截图失败");
        app.wait_ms(700);
        let d = app.screenshot().expect("截图失败");
        let paused_diff = c.mean_abs_diff(&d);
        common::desktop::assert_with_shot(
            app,
            paused_diff < 0.01,
            &format!("暂停后画面仍在变化（diff={paused_diff:.4}）"),
        );

        app.key("Return");
        app.wait_ms(600);
        let e = app.screenshot().expect("截图失败");
        app.wait_ms(500);
        let f = app.screenshot().expect("截图失败");
        let resumed_diff = e.mean_abs_diff(&f);
        common::desktop::assert_with_shot(
            app,
            resumed_diff > 0.05,
            &format!("继续播放后画面没恢复（diff={resumed_diff:.4}）"),
        );
    })
    .unwrap_or_else(|e| panic!("{e}"));
}

/// vim 历史导航的键位真的接上了：↓ 进入、x 标记、d 删除。
/// 用隔离的 `XDG_CACHE_HOME`，不碰用户真实历史。
#[test]
fn vim_history_keys_drive_the_real_window() {
    let dir = std::env::temp_dir().join(format!("dy-live-gui-hist-{}", std::process::id()));
    let cache = dir.join("dy-live-tui");
    if let Err(err) = std::fs::create_dir_all(&cache) {
        eprintln!("跳过：创建临时缓存失败：{err}");
        return;
    }
    if let Err(err) = std::fs::write(
        cache.join("history.tsv"),
        "111\t主播A\t标题A\n222\t主播B\t标题B\n333\t主播C\t标题C\n",
    ) {
        eprintln!("跳过：写入临时历史失败：{err}");
        return;
    }
    let cache_root = dir.to_string_lossy().into_owned();

    with_app(&[("XDG_CACHE_HOME", &cache_root)], |app| {
        let base = app.screenshot().expect("截图失败");

        // ↓ 进入历史导航：光标 + 提示行都会变。
        app.key("Down");
        app.wait_ms(400);
        let nav = app.screenshot().expect("截图失败");
        let nav_diff = nav
            .region_pct(0.0, 20.0, 100.0, 45.0)
            .mean_abs_diff(&base.region_pct(0.0, 20.0, 100.0, 45.0));
        common::desktop::assert_with_shot(
            app,
            nav_diff > 0.02,
            &format!("按 ↓ 后历史区域没变化（diff={nav_diff:.4}），导航可能没接上"),
        );

        // j 在导航模式里移动到下一条（输入框内容也跟着变）。
        app.key("j");
        app.wait_ms(350);
        let moved = app.screenshot().expect("截图失败");
        let moved_diff = moved
            .region_pct(0.0, 20.0, 100.0, 45.0)
            .mean_abs_diff(&nav.region_pct(0.0, 20.0, 100.0, 45.0));
        common::desktop::assert_with_shot(
            app,
            moved_diff > 0.01,
            &format!("按 j 后选中行没移动（diff={moved_diff:.4}）"),
        );

        // x 标记当前行（出现 [x]）。
        app.key("x");
        app.wait_ms(300);
        let marked = app.screenshot().expect("截图失败");
        let mark_diff = marked
            .region_pct(0.0, 20.0, 100.0, 45.0)
            .mean_abs_diff(&moved.region_pct(0.0, 20.0, 100.0, 45.0));
        common::desktop::assert_with_shot(
            app,
            mark_diff > 0.001,
            &format!("按 x 后没有出现标记（diff={mark_diff:.4}）"),
        );

        // d 删除标记行：列表整体上移。
        app.key("d");
        app.wait_ms(400);
        let deleted = app.screenshot().expect("截图失败");
        let del_diff = deleted
            .region_pct(0.0, 20.0, 100.0, 45.0)
            .mean_abs_diff(&marked.region_pct(0.0, 20.0, 100.0, 45.0));
        common::desktop::assert_with_shot(
            app,
            del_diff > 0.02,
            &format!("按 d 后历史列表没删除（diff={del_diff:.4}）"),
        );
        assert!(app.is_alive(), "历史导航后进程退出了");
    })
    .unwrap_or_else(|e| panic!("{e}"));

    let _ = std::fs::remove_dir_all(&dir);
}

/// `d` 打开设置面板 → 布局变化；`Esc` 回清晰度页 → 视频消失。
#[test]
fn settings_panel_toggles_and_escape_leaves_player() {
    let envs = autoplay().unwrap_or_else(|e| {
        eprintln!("跳过：{e}");
        Vec::new()
    });
    if envs.is_empty() {
        return;
    }
    with_app(&env_refs(&envs), |app| {
        app.wait_for_video(Duration::from_secs(20))
            .expect("没等到视频画面");

        let before = app.screenshot().expect("截图失败");
        app.key("d");
        app.wait_ms(500);
        let after = app.screenshot().expect("截图失败");
        let layout_diff = before.mean_abs_diff(&after);
        common::desktop::assert_with_shot(
            app,
            layout_diff > 0.02,
            &format!("按 d 之后布局没变（diff={layout_diff:.4}）"),
        );

        app.key("Escape");
        app.wait_ms(700);
        let home = app.screenshot().expect("截图失败");
        let video_colorful = home.region_pct(5.0, 18.0, 90.0, 55.0).colorful_fraction(40);
        common::desktop::assert_with_shot(
            app,
            video_colorful < 0.02,
            &format!("离开播放页后视频区域还在（彩色占比 {video_colorful:.3}）"),
        );
        assert!(app.is_alive(), "离开播放页后进程退出了");
    })
    .unwrap_or_else(|e| panic!("{e}"));
}
