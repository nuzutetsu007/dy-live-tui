//! `dy-live-gui`：抖音直播的 GPUI Kit 桌面客户端。
//!
//! 阶段 M2：先跑通 Home / Resolve / Discover 三个页面的交互，
//! 播放暂时交给系统 mpv（M3 会替换成 rsmpv 内嵌播放）。

mod app;
mod danmaku;
mod player;

use app::DyLive;
use gpui_kit::{AppContext as _, KeyBinding};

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

            cx.bind_keys([
                KeyBinding::new("tab", app::OpenDiscoverAction, None),
                KeyBinding::new("escape", app::GoHomeAction, None),
                KeyBinding::new("up", app::MoveUpAction, None),
                KeyBinding::new("down", app::MoveDownAction, None),
                KeyBinding::new("enter", app::ConfirmAction, Some("Page")),
                KeyBinding::new("r", app::LoadMoreAction, Some("Page")),
                KeyBinding::new("shift-r", app::ReloadAction, Some("Page")),
                KeyBinding::new("s", app::SortAction, Some("Page")),
                KeyBinding::new("p", app::PlayAction, Some("Page")),
                KeyBinding::new("d", app::DanmakuSettingsAction, Some("Page")),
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
            .expect("failed to open window");
        });
}
