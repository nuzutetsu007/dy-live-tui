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

/// `d` 打开弹幕设置行 → 布局变化；`Esc` 回首页 → 视频消失。
#[test]
fn danmaku_panel_toggles_and_escape_leaves_player() {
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
            &format!("回首页后视频区域还在（彩色占比 {video_colorful:.3}）"),
        );
        assert!(app.is_alive(), "回首页后进程退出了");
    })
    .unwrap_or_else(|e| panic!("{e}"));
}
