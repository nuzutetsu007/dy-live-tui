//! `dy-live-tui` 的界面层。
//!
//! 这里只做「状态机 + 渲染」，不碰终端：`main.rs` 负责终端与事件循环，
//! `tests/` 里的用户模拟测试则直接驱动 [`app::App::handle_key`] 并渲染成
//! [`ratatui::backend::TestBackend`] 画面，逐个按键追踪状态跳转。
//!
//! 拆成 lib 的唯一目的就是让集成测试能 `use dy_live_tui::app::…`。

pub mod app;
pub mod mpv;
pub mod ui;
