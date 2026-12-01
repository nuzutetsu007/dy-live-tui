//! `dy-live-core`：抖音直播间的纯逻辑层。
//!
//! 这里不依赖任何 UI 框架：
//! - [`douyin`]：web_rid → 房间信息 + 带签名的直链
//! - [`discover`]：按分区分页的「找直播」
//! - [`history`]：观看历史与缓存目录
//! - [`danmaku`]：抖音弹幕的签名 / Protobuf / WebSocket 协议
//! - [`abogus`]：需要签名的只读接口用的 `a_bogus`

pub mod abogus;
pub mod danmaku;
pub mod discover;
pub mod douyin;
pub mod history;
