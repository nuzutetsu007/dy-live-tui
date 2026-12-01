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

## 桌面端第三方依赖

| 依赖 | 版本 | 许可 | 说明 |
| --- | --- | --- | --- |
| `gpui-kit` / `gpui-base` / `gpui-component` | `=0.12.0` | Apache-2.0 | GPUI Kit 官方组件库 |
| `rsmpv` | `=0.2.1` | MIT OR Apache-2.0 | clean-room libmpv 绑定 |
| `rsmpv-sys` | `=0.1.1` | ISC | 由 mpv client/render 头文件手写 |
| `image` | `0.25` | MIT OR Apache-2.0 | 构造 `RenderImage` 帧 |
| libmpv（系统库） | 2.6.x | GPL-2.0+，或 `-Dgpl=false` 时为 LGPL-2.1+ | 动态链接，不随仓库分发 |

发布包不包含 libmpv 本体；运行时使用系统安装的 `libmpv.so.2`。
如果发行版里的 libmpv 是 GPL 构建，再分发时需要同时满足其 GPL 条款。

