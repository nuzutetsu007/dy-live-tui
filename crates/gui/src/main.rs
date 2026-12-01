//! `dy-live-gui`：抖音直播的 GPUI Kit 桌面客户端。
//!
//! 阶段 M2：先跑通 Home / Resolve / Discover 三个页面的交互，
//! 播放暂时交给系统 mpv（M3 会替换成 rsmpv 内嵌播放）。

mod app;

use app::DyLive;
use gpui_kit::{AppContext as _, KeyBinding};

fn main() {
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
