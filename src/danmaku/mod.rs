//! 抖音直播弹幕：签名、protobuf、协议解码、WebSocket 连接与 mpv 渲染。
//!
//! 协议部分移植自 PureLive（AGPL-3.0）：
//! - `sign.rs`     ← `packages/live_core/lib/src/sites/douyin/douyin_sign.dart`
//! - `pb.rs`       ← `packages/live_danmaku/lib/src/codec/protobuf.dart`
//! - `protocol.rs` ← `packages/live_danmaku/lib/src/sites/douyin.dart`
//!
//! 测试向量在 `tests/fixtures/douyin/`，同样来自 PureLive。

pub mod pb;
pub mod protocol;
pub mod sign;
pub mod ws;
