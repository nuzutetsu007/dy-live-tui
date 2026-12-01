# NOTICE

`dy-live-tui` 本身以 MIT 发布（见 `LICENSE`）。其中**抖音弹幕协议**部分是从
[PureLive](https://github.com/wzgrx/PureLive) 移植的，PureLive 以 **AGPL-3.0** 发布。

| 本仓库 | 来源（PureLive） |
| --- | --- |
| `crates/core/src/danmaku/sign.rs` | `packages/live_core/lib/src/sites/douyin/douyin_sign.dart`（`danmakuSignature` / `xBogus` / RC4 / 字符表） |
| `crates/core/src/danmaku/pb.rs` | `packages/live_danmaku/lib/src/codec/protobuf.dart` |
| `crates/core/src/danmaku/protocol.rs` | `packages/live_danmaku/lib/src/sites/douyin.dart`（`DouyinDanmakuProtocol`） |
| `crates/core/src/danmaku/ws.rs` | `packages/live_danmaku/lib/src/sites/douyin.dart` + `socket_connection.dart`（重连 / 心跳策略） |
| `crates/core/tests/fixtures/douyin/` | `fixtures/douyin/danmaku/S13-vectors/`（测试向量） |

这些文件是 Dart 源码的逐位翻译，不是独立实现。按 AGPL-3.0 的要求，
再分发包含它们的二进制或源码时，需要遵守 AGPL-3.0 的条款（提供对应源码、
保留版权声明等）。如果要把整个项目继续按纯 MIT 发布，需要联系原作者取得
授权，或用 clean-room 方式重写这部分。

PureLive: https://github.com/wzgrx/PureLive
AGPL-3.0: https://www.gnu.org/licenses/agpl-3.0.html
