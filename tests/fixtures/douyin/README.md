# 抖音弹幕测试向量

从 [PureLive](https://github.com/wzgrx/PureLive)（AGPL-3.0）的
`fixtures/douyin/danmaku/S13-vectors/` 原样复制，用于 `src/danmaku/protocol.rs`
里的解码对照测试。

- `frames.jsonl`：一行一帧，`b64` 是原始字节；`line` 就是行号（从 1 开始）。
- `expected.json`：每个向量的期望效果。`send` 是要回的 ack，`message` 是解出来的消息。
- 录制样本 `S13-live` 的负载都是未压缩的 protobuf，也没有 `createTime`、坏帧、
  别的房间、2^63 以上的编号，所以这里用合成帧补齐。
- 共 25 个向量。其中 6 个是本仓库的解码器与 PureLive 3.x **有意不同**的，
  `protocol.rs` 里单独断言：
  - `malformed-chat-before-good-chat` / `malformed-online-before-good-chat`：
    一条坏消息不影响同一帧后面的好消息；
  - `create-time-out-of-range`：`createTime` 超范围时仍保留消息，时间留空；
  - `uint64-ids-above-2^63`：编号按无符号解析；
  - `online-counts`：优先用 `total`（字段 3），而不是展示文案；
  - `other-methods-ignored`：礼物消息也会被解出来。

原始对照测试：`packages/live_danmaku/test/sites/douyin_test.dart`。
