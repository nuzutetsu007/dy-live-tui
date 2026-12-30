//! `dy-live-gui`：抖音直播的 GPUI Kit 桌面客户端。
//!
//! 阶段 M2：先跑通 Home / Resolve / Discover 三个页面的交互，
//! 播放暂时交给系统 mpv（M3 会替换成 rsmpv 内嵌播放）。

mod app;
mod danmaku;
mod player;

use app::DyLive;
use gpui_kit::{AppContext as _, KeyBinding, TaskExt as _};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|arg| arg == "--probe") {
        let Some(url) = args.get(pos + 1) else {
            eprintln!("用法: dy-live-gui --probe <直播直链或本地文件> [out.ppm]");
            std::process::exit(2);
        };
        let out = args
            .get(pos + 2)
            .map(String::as_str)
            .unwrap_or("/tmp/dy-live-probe.ppm");
        match player::probe(url, out) {
            Ok(()) => return,
            Err(err) => {
                eprintln!("probe 失败: {err}");
                std::process::exit(1);
            }
        }
    }

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            // 默认暗色模式。
            gpui_kit::component::Theme::change(gpui_kit::component::ThemeMode::Dark, None, cx);

            // 键位尽量对齐 TUI：j/k 选择、g/G 首尾、h/l 切分区、[ ] 子分区、
            // x/Space 标记、d 删除、r 下一批、Shift-R 重来。
            cx.bind_keys([
                // 全局：方向键和 Esc 在所有页面都可用。
                KeyBinding::new("escape", app::EscapeAction, None),
                KeyBinding::new("up", app::MoveUpAction, None),
                KeyBinding::new("down", app::MoveDownAction, None),
                // 输入页：Tab 去「找直播」。
                KeyBinding::new("tab", app::OpenDiscoverAction, Some("DyLive")),
                // 历史导航（vim）：只在导航模式下生效，避免抢输入框的字符。
                KeyBinding::new("enter", app::ConfirmAction, Some("History")),
                KeyBinding::new("j", app::MoveDownAction, Some("History")),
                KeyBinding::new("k", app::MoveUpAction, Some("History")),
                KeyBinding::new("g", app::MoveFirstAction, Some("History")),
                KeyBinding::new("shift-g", app::MoveLastAction, Some("History")),
                KeyBinding::new("x", app::HistoryToggleMarkAction, Some("History")),
                KeyBinding::new("space", app::HistoryToggleMarkAction, Some("History")),
                KeyBinding::new("shift-v", app::HistoryMarkAllAction, Some("History")),
                KeyBinding::new("ctrl-a", app::HistoryMarkAllAction, Some("History")),
                KeyBinding::new("d", app::HistoryDeleteAction, Some("History")),
                KeyBinding::new("delete", app::HistoryDeleteAction, Some("History")),
                // 列表页（清晰度 / 找直播 / 播放）。
                KeyBinding::new("j", app::MoveDownAction, Some("Page")),
                KeyBinding::new("k", app::MoveUpAction, Some("Page")),
                KeyBinding::new("g", app::MoveFirstAction, Some("Page")),
                KeyBinding::new("shift-g", app::MoveLastAction, Some("Page")),
                // 清晰度：Enter 播放、f 强制、p 重测、r 重解析。
                KeyBinding::new("enter", app::ConfirmAction, Some("Quality")),
                KeyBinding::new("f", app::ForcePlayAction, Some("Quality")),
                KeyBinding::new("p", app::LoadMoreAction, Some("Quality")),
                KeyBinding::new("r", app::ReloadAction, Some("Quality")),
                KeyBinding::new("shift-r", app::ReloadAction, Some("Quality")),
                // 找直播：h/l 切分区、[ ] 子分区、s 排序、r 下一批、R 刷新。
                KeyBinding::new("enter", app::ConfirmAction, Some("Discover")),
                KeyBinding::new("h", app::PrevCategoryAction, Some("Discover")),
                KeyBinding::new("left", app::PrevCategoryAction, Some("Discover")),
                KeyBinding::new("l", app::NextCategoryAction, Some("Discover")),
                KeyBinding::new("right", app::NextCategoryAction, Some("Discover")),
                KeyBinding::new("[", app::PrevSubAction, Some("Discover")),
                KeyBinding::new("]", app::NextSubAction, Some("Discover")),
                KeyBinding::new("s", app::SortAction, Some("Discover")),
                KeyBinding::new("r", app::LoadMoreAction, Some("Discover")),
                KeyBinding::new("shift-r", app::ReloadAction, Some("Discover")),
                // 播放页（对齐 YouTube）：Space/K 暂停、J/L ±10s、←/→ ±5s、
                // ↑/↓ 音量、M 静音、C 弹幕、F 全屏、D 设置、R 重连。
                KeyBinding::new("space", app::ConfirmAction, Some("Player")),
                KeyBinding::new("enter", app::ConfirmAction, Some("Player")),
                KeyBinding::new("k", app::ConfirmAction, Some("Player")),
                KeyBinding::new("j", app::SeekBackAction, Some("Player")),
                KeyBinding::new("l", app::SeekForwardAction, Some("Player")),
                KeyBinding::new("left", app::SeekBackSmallAction, Some("Player")),
                KeyBinding::new("right", app::SeekForwardSmallAction, Some("Player")),
                KeyBinding::new("up", app::VolumeUpAction, Some("Player")),
                KeyBinding::new("down", app::VolumeDownAction, Some("Player")),
                KeyBinding::new("m", app::MuteAction, Some("Player")),
                KeyBinding::new("c", app::DanmakuToggleAction, Some("Player")),
                KeyBinding::new("d", app::DanmakuSettingsAction, Some("Player")),
                KeyBinding::new("f", app::FullscreenAction, Some("Player")),
                KeyBinding::new("r", app::ReloadAction, Some("Player")),
            ]);

            gpui_kit::open_window(
                gpui_kit::WindowOptions {
                    focus: true,
                    titlebar: Some(gpui_kit::TitlebarOptions {
                        title: Some("dy-live".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                |window, cx| cx.new(|cx| DyLive::new(window, cx)),
            )
            .detach_and_log_err(cx);
        });
}
