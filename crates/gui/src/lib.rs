//! `dy-live-gui` 的界面层。
//!
//! 只有 [`state`] 是公用的：它是与 GPUI 无关的纯状态机，`tests/` 里的
//! 用户模拟测试直接驱动它。<模块 `app` / `player` 只在二进制里编译，
//! 因为它们需要 GPUI 窗口和 libmpv，测试环境不加载。

pub mod state;
