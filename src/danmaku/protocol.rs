//! 抖音弹幕协议：连接参数、心跳、ack 与帧解码。
//!
//! 移植自 PureLive `packages/live_danmaku/lib/src/sites/douyin.dart`（AGPL-3.0）
//! 的 `DouyinDanmakuProtocol`。只做编解码，不碰 I/O。

use super::pb::{self, Writer};
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};

/// 两个 web IM 边缘，按顺序轮换。
pub const HOSTS: [&str; 2] = [
    "webcast100-ws-web-lq.douyin.com",
    "webcast100-ws-web-hl.douyin.com",
];
pub const PATH: &str = "/webcast/im/push/v2/";

/// 弹幕握手用的 UA（3.x 的桌面 Chrome 134；`browser_version` 从它派生）。
pub const HANDSHAKE_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";

/// 心跳间隔与静默上限（PureLive 的 socketPolicy）。
pub const HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(10);
pub const INACTIVITY: std::time::Duration = std::time::Duration::from_secs(45);

const VERSION_CODE: &str = "180800";
const SDK_VERSION: &str = "1.0.15";
const AID: &str = "6383";

/// 一场直播的弹幕参数。
#[derive(Debug, Clone)]
pub struct Args {
    /// 房间页 id（`live.douyin.com/<web_rid>`），只用于 Referer。
    pub web_rid: String,
    /// 本场的内部 room_id（`data.data[0].id_str`），不是 web_rid。
    pub room_id: String,
    /// 19 位访客号（`user_unique_id`）。
    pub user_id: String,
    /// `ttwid=…`，没有就空。
    pub cookie: String,
}

/// 握手头。
pub fn headers(args: &Args, ua: &str) -> Vec<(&'static str, String)> {
    let mut out = vec![
        ("User-Agent", ua.to_string()),
        ("Origin", "https://live.douyin.com".to_string()),
        (
            "Referer",
            format!("https://live.douyin.com/{}", args.web_rid),
        ),
    ];
    if !args.cookie.trim().is_empty() {
        out.push(("Cookie", args.cookie.clone()));
    }
    out
}

/// 两个连接地址。`signature` 里含 `+` `/`，在这里统一编码。
pub fn endpoints(args: &Args, signature: &str, now_ms: u64, ua: &str) -> Vec<String> {
    let browser_version = ua.strip_prefix("Mozilla/").unwrap_or(ua);
    let cursor = format!("h-1_t-{now_ms}_r-1_d-1_u-1");
    let params: [(&str, &str); 31] = [
        ("app_name", "douyin_web"),
        ("version_code", VERSION_CODE),
        ("webcast_sdk_version", SDK_VERSION),
        ("update_version_code", SDK_VERSION),
        ("compress", "gzip"),
        ("cursor", &cursor),
        ("host", "https://live.douyin.com"),
        ("aid", AID),
        ("live_id", "1"),
        ("did_rule", "3"),
        ("debug", "false"),
        ("maxCacheMessageNumber", "20"),
        ("endpoint", "live_pc"),
        ("support_wrds", "1"),
        ("im_path", "/webcast/im/fetch/"),
        ("user_unique_id", &args.user_id),
        ("device_platform", "web"),
        ("cookie_enabled", "true"),
        ("screen_width", "1920"),
        ("screen_height", "1080"),
        ("browser_language", "zh-CN"),
        ("browser_platform", "Win32"),
        ("browser_name", "Mozilla"),
        ("browser_version", browser_version),
        ("browser_online", "true"),
        ("tz_name", "Asia/Shanghai"),
        ("identity", "audience"),
        ("room_id", &args.room_id),
        ("need_persist_msg_count", "15"),
        ("heartbeatDuration", "0"),
        ("signature", signature),
    ];
    let query = params
        .iter()
        .map(|(k, v)| format!("{k}={}", encode_value(v)))
        .collect::<Vec<_>>()
        .join("&");
    HOSTS
        .iter()
        .map(|host| format!("wss://{host}{PATH}?{query}"))
        .collect()
}

/// 与 Dart `Uri(queryParameters:)` 一致：空格写成 `+`，其余非 unreserved 全部转义。
fn encode_value(v: &str) -> String {
    const SET: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~');
    utf8_percent_encode(v, SET).to_string().replace("%20", "+")
}

/// 心跳 / 加入帧：`PushFrame{payloadType: "hb"}`（4 字节 `3a 02 68 62`）。
pub fn heartbeat() -> Vec<u8> {
    let mut w = Writer::new();
    w.string(7, "hb");
    w.finish()
}

/// ack 帧：`PushFrame{logId, payloadType: "ack", payload: internalExt}`。
/// 三个字段都显式写，空值也写（与 3.x 生成的类一致）。
pub fn ack(log_id: i64, internal_ext: &str) -> Vec<u8> {
    let mut w = Writer::new();
    w.integer(2, log_id as u64);
    w.string(7, "ack");
    w.string(8, internal_ext);
    w.finish()
}

/// 解出来的一条弹幕 / 事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Chat {
        user: String,
        user_id: String,
        text: String,
        id: String,
        at_ms: Option<i64>,
    },
    Gift {
        user: String,
        name: String,
        count: u32,
        price: Option<i64>,
        id: String,
    },
    Online(u64),
}

#[derive(Debug, Default)]
pub struct Decoded {
    /// 需要回给服务端的 ack 帧（`needAck` 为真时）。
    pub ack: Option<Vec<u8>>,
    pub events: Vec<Event>,
}

/// 解一帧。整帧（PushFrame / gzip / Response / Message 外壳）读不出来时返回 Err，
/// 调用方应当整帧丢弃、也不回 ack。
pub fn decode(frame: &[u8], room_id: &str) -> Result<Decoded, String> {
    let push = pb::decode(frame)?;
    // headers 必须可读（内容不用）
    push.try_messages(5)?;

    let payload = push.bytes(8).unwrap_or(&[]);
    let encoding = push.string(6).unwrap_or_default().to_ascii_lowercase();
    let gzipped =
        encoding == "gzip" || (payload.len() >= 2 && payload[0] == 0x1f && payload[1] == 0x8b);
    let raw = if gzipped {
        use std::io::Read;
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(payload)
            .read_to_end(&mut out)
            .map_err(|e| format!("gzip 解压失败: {e}"))?;
        out
    } else {
        payload.to_vec()
    };

    let response = pb::decode(&raw)?;
    let envelopes = response.try_messages(1)?;
    // routeParams 也要能读（内容不用）
    response.try_messages(7)?;

    let mut events = Vec::new();
    for envelope in &envelopes {
        let method = envelope.string(1).unwrap_or_default();
        let payload = envelope.bytes(2).unwrap_or(&[]);
        let envelope_id = envelope.integer(3).unwrap_or(0);
        let event = match method.as_str() {
            "WebcastChatMessage" => chat(payload, envelope_id, room_id),
            "WebcastGiftMessage" => gift(payload, envelope_id, room_id),
            "WebcastRoomUserSeqMessage" => online(payload),
            _ => None,
        };
        if let Some(event) = event {
            events.push(event);
        }
    }

    let ack = if response.flag(9) {
        Some(ack(
            push.integer(2).unwrap_or(0),
            &response.string(5).unwrap_or_default(),
        ))
    } else {
        None
    };

    Ok(Decoded { ack, events })
}

/// `ChatMessage{common 1, user 2, content 3, eventTime 15}`,
/// `Common{msgId 2, roomId 3, createTime 4}`, `User{id 1, nickName 3}`。
fn chat(payload: &[u8], envelope_id: i64, room_id: &str) -> Option<Event> {
    let chat = pb::decode(payload).ok()?;
    let common = chat.message(1);
    let user = chat.message(2);

    let chat_room = common
        .as_ref()
        .map(|c| c.unsigned_string(3))
        .unwrap_or_else(|| "0".into());
    if chat_room != "0" && chat_room != room_id {
        return None;
    }

    let common_id = common
        .as_ref()
        .map(|c| c.unsigned_string(2))
        .unwrap_or_else(|| "0".into());
    let id = if common_id != "0" {
        common_id
    } else if envelope_id != 0 {
        envelope_id.to_string()
    } else {
        String::new()
    };

    let create_time = common.as_ref().and_then(|c| c.integer(4)).unwrap_or(0);
    let event_time = chat.integer(15).unwrap_or(0);
    let at_ms = if create_time > 0 {
        let ms = milliseconds(create_time);
        if ms > MAX_EPOCH_MS {
            return None;
        }
        Some(ms)
    } else if event_time > 0 && milliseconds(event_time) <= MAX_EPOCH_MS {
        Some(milliseconds(event_time))
    } else {
        None
    };

    Some(Event::Chat {
        user: user.as_ref().and_then(|u| u.string(3)).unwrap_or_default(),
        user_id: user
            .as_ref()
            .map(|u| u.unsigned_string(1))
            .unwrap_or_else(|| "0".into()),
        text: chat.string(3).unwrap_or_default(),
        id,
        at_ms,
    })
}

/// `GiftMessage`: common 1, repeat 5, groupCount 4, combo 6, user 7,
/// receiver 8, group 11, gift 15；`GiftStruct{image 1, id 5, unitPrice 12, name 16}`。
fn gift(payload: &[u8], envelope_id: i64, room_id: &str) -> Option<Event> {
    if payload.len() > 262_144 {
        return None;
    }
    let msg = pb::decode(payload).ok()?;
    let common = msg.message(1);
    let actual_room = common
        .as_ref()
        .map(|c| c.unsigned_string(3))
        .unwrap_or_else(|| "0".into());
    if actual_room != "0" && actual_room != room_id {
        return None;
    }

    let item = msg.message(15);
    let gift_id = item
        .as_ref()
        .and_then(|i| i.unsigned(5))
        .or_else(|| msg.unsigned(2))
        .unwrap_or(0);
    let name = item
        .as_ref()
        .and_then(|i| i.string(16))
        .unwrap_or_default()
        .trim()
        .to_string();
    if gift_id == 0 && name.is_empty() {
        return None;
    }

    let count = |v: Option<i64>| -> u32 {
        match v {
            Some(n) if (0..=1_000_000).contains(&n) => n as u32,
            _ => 0,
        }
    };
    let repeat = count(msg.integer(5));
    let group = count(msg.integer(4));
    let combo = count(msg.integer(6));
    let count = if repeat > 0 {
        repeat
    } else if group > 0 {
        group
    } else if combo > 0 {
        combo
    } else {
        1
    };

    let price = item
        .as_ref()
        .and_then(|i| i.integer(12))
        .filter(|p| (0..=1_000_000_000).contains(p));

    let sender = msg.message(7);
    let raw_id = common
        .as_ref()
        .map(|c| c.unsigned_string(2))
        .unwrap_or_else(|| envelope_id.to_string());

    Some(Event::Gift {
        user: sender
            .as_ref()
            .and_then(|u| u.string(3))
            .unwrap_or_default(),
        name,
        count,
        price,
        id: raw_id,
    })
}

/// `RoomUserSeqMessage`: 并发观众 `total` 3，取不到时退回 `onlineUserForAnchor` 10（`30.6万`）。
fn online(payload: &[u8]) -> Option<Event> {
    let msg = pb::decode(payload).ok()?;
    let total = msg.integer(3).unwrap_or(0);
    if total > 0 {
        return Some(Event::Online(total as u64));
    }
    let text = msg.string(10).unwrap_or_default();
    if !text.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let value = parse_audience_number(&text);
    if value == 0 {
        None
    } else {
        Some(Event::Online(value))
    }
}

/// `30.6万` / `1.2亿` / `12,345` → 数值（移植自 PureLive `parseAudienceNumber`）。
pub fn parse_audience_number(text: &str) -> u64 {
    let normalized: String = text
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| *c != ',' && *c != '，')
        .collect();
    let digits: String = normalized
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let number: f64 = digits.parse().unwrap_or(0.0);
    let suffix = normalized[digits.len()..].trim_start();
    let multiplier = if suffix.starts_with('亿') {
        100_000_000.0
    } else if suffix.starts_with('万') || suffix.starts_with('w') {
        10_000.0
    } else if suffix.starts_with('千') || suffix.starts_with('k') {
        1_000.0
    } else if suffix.starts_with('m') {
        1_000_000.0
    } else {
        1.0
    };
    (number * multiplier).round() as u64
}

/// 超过 10^11 按毫秒，否则按秒。
fn milliseconds(t: i64) -> i64 {
    if t > 100_000_000_000 {
        t
    } else {
        t * 1000
    }
}

const MAX_EPOCH_MS: i64 = 8_640_000_000_000_000;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value as Json;

    const VECTORS_FRAMES: &str = include_str!("../../tests/fixtures/douyin/frames.jsonl");
    const VECTORS_EXPECTED: &str = include_str!("../../tests/fixtures/douyin/expected.json");

    /// 录制时的真实握手地址（`fixtures/douyin/danmaku/S13-live/meta.json`）。
    const RECORDED_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";

    fn args(web_rid: &str, room_id: &str, user_id: &str) -> Args {
        Args {
            web_rid: web_rid.into(),
            room_id: room_id.into(),
            user_id: user_id.into(),
            cookie: String::new(),
        }
    }

    #[test]
    fn heartbeat_is_four_bytes() {
        assert_eq!(heartbeat(), vec![0x3a, 0x02, 0x68, 0x62]);
    }

    #[test]
    fn endpoints_match_recorded_handshake() {
        let a = args("148108118778", "7690183442860198697", "2824504236962640624");
        let urls = endpoints(&a, "6l+ErMiddwgL2Tah", 1_790_519_970_273, RECORDED_UA);
        let want = concat!(
            "wss://webcast100-ws-web-lq.douyin.com/webcast/im/push/v2/?app_name=douyin_web&",
            "version_code=180800&webcast_sdk_version=1.0.15&update_version_code=1.0.15&compress=gzip&",
            "cursor=h-1_t-1790519970273_r-1_d-1_u-1&host=https%3A%2F%2Flive.douyin.com&aid=6383&",
            "live_id=1&did_rule=3&debug=false&maxCacheMessageNumber=20&endpoint=live_pc&support_wrds=1&",
            "im_path=%2Fwebcast%2Fim%2Ffetch%2F&user_unique_id=2824504236962640624&device_platform=web&",
            "cookie_enabled=true&screen_width=1920&screen_height=1080&browser_language=zh-CN&",
            "browser_platform=Win32&browser_name=Mozilla&browser_version=5.0+%28Windows+NT+10.0%3B+",
            "Win64%3B+x64%29+AppleWebKit%2F537.36+%28KHTML%2C+like+Gecko%29+Chrome%2F134.0.0.0+",
            "Safari%2F537.36&browser_online=true&tz_name=Asia%2FShanghai&identity=audience&",
            "room_id=7690183442860198697&need_persist_msg_count=15&heartbeatDuration=0&",
            "signature=6l%2BErMiddwgL2Tah"
        );
        assert_eq!(urls[0], want);
        assert_eq!(
            urls[1],
            want.replace("webcast100-ws-web-lq", "webcast100-ws-web-hl")
        );
    }

    #[test]
    fn audience_numbers() {
        assert_eq!(parse_audience_number("30.6万"), 306_000);
        assert_eq!(parse_audience_number("1.2亿"), 120_000_000);
        assert_eq!(parse_audience_number("12,345"), 12_345);
        assert_eq!(parse_audience_number("3.5k"), 3_500);
        assert_eq!(parse_audience_number(""), 0);
    }

    /// 逐帧对照 PureLive 的 25 个合成向量（`S13-vectors`）。
    ///
    /// 4 个向量是新解码器与 3.x 有意不同的，单独断言，见 README。
    #[test]
    fn decodes_synthetic_vectors() {
        let expected: Json = serde_json::from_str(VECTORS_EXPECTED).unwrap();
        let vectors = expected["value"]["vectors"].as_array().unwrap();

        let divergent = [
            "malformed-chat-before-good-chat",
            "malformed-online-before-good-chat",
            "create-time-out-of-range",
            "uint64-ids-above-2^63",
            "online-counts",
            "other-methods-ignored",
        ];

        let mut checked = 0;
        for vector in vectors {
            let name = vector["vector"].as_str().unwrap();
            if divergent.contains(&name) {
                continue;
            }
            let a = &vector["args"];
            let room_id = a["roomId"].as_str().unwrap();
            let frames: Vec<&Json> = vector["frames"].as_array().unwrap().iter().collect();
            for (frame, want) in frames.iter().zip(vector["frames"].as_array().unwrap()) {
                let line = frame["line"].as_u64().unwrap();
                let bytes = frame_bytes(line);
                let got = decode(&bytes, room_id);
                let effects = want["effects"].as_array().unwrap();

                // 整帧坏掉：3.x 一个效果都没有（不回 ack）
                let got = match got {
                    Ok(got) => got,
                    Err(_) => {
                        assert!(
                            effects
                                .iter()
                                .all(|e| !e.as_object().unwrap().contains_key("send")),
                            "{name} line {line}: 我们判坏帧但期望里有 ack"
                        );
                        checked += 1;
                        continue;
                    }
                };

                let want_ack = effects.iter().find_map(|e| e["send"].as_str());
                match want_ack {
                    Some(b64) => assert_eq!(
                        got.ack.as_deref(),
                        Some(b64_decode(b64).as_slice()),
                        "{name} line {line}: ack"
                    ),
                    None => assert!(got.ack.is_none(), "{name} line {line}: 不该有 ack"),
                }

                let want_messages: Vec<&Json> =
                    effects.iter().filter_map(|e| e.get("message")).collect();
                assert_eq!(
                    got.events.len(),
                    want_messages.len(),
                    "{name} line {line}: 事件数 {:?} vs {:?}",
                    got.events,
                    want_messages
                );
                let times = event_times(&bytes);
                for (event, want) in got.events.iter().zip(want_messages) {
                    assert_event(name, line, event, want, &times);
                }
                checked += 1;
            }
        }
        assert!(checked >= 30, "只对照了 {checked} 帧");
    }

    /// 4 个有意不同的向量：新解码器不会因为一条坏消息丢掉后面的好消息。
    #[test]
    fn divergent_vectors() {
        let cases = [
            ("malformed-chat-before-good-chat", 33, 1),
            ("malformed-online-before-good-chat", 34, 1),
            ("create-time-out-of-range", 35, 1),
            ("uint64-ids-above-2^63", 36, 1),
        ];
        for (name, line, want_chats) in cases {
            let vector = vector(name);
            let room_id = vector["args"]["roomId"].as_str().unwrap();
            let got = decode(&frame_bytes(line), room_id).unwrap();
            assert!(got.ack.is_some(), "{name} line {line}: 应该回 ack");
            let chats = got
                .events
                .iter()
                .filter(|e| matches!(e, Event::Chat { .. }))
                .count();
            assert_eq!(chats, want_chats, "{name} line {line}: {:?}", got.events);
        }
    }

    /// `other-methods-ignored`：3.x 只认聊天和在线人数，礼物是新加的解码；
    /// 这里断言礼物确实被识别（字段极简，只有 id）。
    #[test]
    fn gift_is_decoded() {
        let vector = vector("other-methods-ignored");
        let room_id = vector["args"]["roomId"].as_str().unwrap();
        let got = decode(&frame_bytes(20), room_id).unwrap();
        assert!(
            matches!(got.events.as_slice(), [Event::Gift { count: 1, .. }]),
            "{:?}",
            got.events
        );
    }

    /// `online-counts`：新解码器优先用 `total`（3），不看展示文案里有没有数字，
    /// 所以 8 条都在、值也不同。
    #[test]
    fn online_counts_prefers_total() {
        let vector = vector("online-counts");
        let room_id = vector["args"]["roomId"].as_str().unwrap();
        let got = decode(&frame_bytes(19), room_id).unwrap();
        let values: Vec<u64> = got
            .events
            .iter()
            .map(|e| match e {
                Event::Online(v) => *v,
                other => panic!("不是在线人数: {other:?}"),
            })
            .collect();
        assert_eq!(
            values,
            vec![305_503, 305_503, 305_503, 305_503, 305_503, 305_503, 42, 305_503]
        );
    }

    fn vector(name: &str) -> Json {
        let expected: Json = serde_json::from_str(VECTORS_EXPECTED).unwrap();
        expected["value"]["vectors"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["vector"] == name)
            .unwrap()
            .clone()
    }

    /// 每帧里每条聊天自己的 `eventTime`（按解码后的 messageId 索引），
    /// 用来补 3.x 期望里 `sentAt: null` 的缺口（PureLive `_withEventTime`）。
    fn event_times(frame: &[u8]) -> std::collections::HashMap<String, i64> {
        use std::io::Read;
        let mut out = std::collections::HashMap::new();
        let Ok(push) = pb::decode(frame) else {
            return out;
        };
        let payload = push.bytes(8).unwrap_or(&[]);
        let encoding = push.string(6).unwrap_or_default().to_ascii_lowercase();
        let gzipped =
            encoding == "gzip" || (payload.len() >= 2 && payload[0] == 0x1f && payload[1] == 0x8b);
        let raw = if gzipped {
            let mut buf = Vec::new();
            if flate2::read::GzDecoder::new(payload)
                .read_to_end(&mut buf)
                .is_err()
            {
                return out;
            }
            buf
        } else {
            payload.to_vec()
        };
        let Ok(response) = pb::decode(&raw) else {
            return out;
        };
        let Ok(envelopes) = response.try_messages(1) else {
            return out;
        };
        for envelope in envelopes {
            if envelope.string(1).as_deref() != Some("WebcastChatMessage") {
                continue;
            }
            let Some(body) = envelope.bytes(2) else {
                continue;
            };
            let Ok(chat) = pb::decode(body) else {
                continue;
            };
            let time = chat.integer(15).unwrap_or(0);
            if time <= 0 {
                continue;
            }
            let common_id = chat
                .message(1)
                .map(|c| c.unsigned_string(2))
                .unwrap_or_else(|| "0".into());
            let envelope_id = envelope.integer(3).unwrap_or(0);
            let id = if common_id != "0" {
                common_id
            } else if envelope_id != 0 {
                envelope_id.to_string()
            } else {
                String::new()
            };
            let key = if id.is_empty() {
                String::new()
            } else {
                format!("douyin:{id}")
            };
            out.insert(key, time);
        }
        out
    }

    fn frame_bytes(line: u64) -> Vec<u8> {
        for (index, raw) in VECTORS_FRAMES.lines().enumerate() {
            if raw.trim().is_empty() {
                continue;
            }
            if index as u64 + 1 == line {
                let v: Json = serde_json::from_str(raw).unwrap();
                return b64_decode(v["b64"].as_str().unwrap());
            }
        }
        panic!("找不到第 {line} 帧");
    }

    fn assert_event(
        name: &str,
        line: u64,
        got: &Event,
        want: &Json,
        times: &std::collections::HashMap<String, i64>,
    ) {
        match got {
            Event::Chat {
                user,
                user_id,
                text,
                id,
                at_ms,
            } => {
                assert_eq!(want["type"], "chat", "{name} line {line}");
                assert_eq!(user, want["userName"].as_str().unwrap());
                assert_eq!(user_id, want["userId"].as_str().unwrap());
                assert_eq!(text, want["message"].as_str().unwrap());
                let want_id = want["messageId"].as_str().unwrap();
                let got_id = if id.is_empty() {
                    String::new()
                } else {
                    format!("douyin:{id}")
                };
                assert_eq!(got_id, want_id, "{name} line {line}");
                // 3.x 只认 createTime；新解码器在没有 createTime 时用 eventTime 兜底
                // （PureLive 的 `_withEventTime`），所以期望值里 null 的要用 eventTime 补上。
                match want["sentAt"].as_i64() {
                    Some(ms) => assert_eq!(*at_ms, Some(ms), "{name} line {line}"),
                    None => match times.get(&got_id) {
                        Some(&t) if t > 0 && milliseconds(t) <= MAX_EPOCH_MS => assert_eq!(
                            *at_ms,
                            Some(milliseconds(t)),
                            "{name} line {line}: eventTime 兜底"
                        ),
                        _ => assert_eq!(*at_ms, None, "{name} line {line}"),
                    },
                }
            }
            Event::Online(value) => {
                assert_eq!(want["type"], "online", "{name} line {line}");
                assert_eq!(
                    *value as i64,
                    want["data"]["value"].as_i64().unwrap(),
                    "{name} line {line}"
                );
            }
            Event::Gift { .. } => panic!("{name} line {line}: 向量里不该有礼物"),
        }
    }

    /// 最小的 base64 解码（避免为测试多引一个依赖）。
    fn b64_decode(s: &str) -> Vec<u8> {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = Vec::new();
        let mut acc = 0u32;
        let mut bits = 0u32;
        for c in s.bytes() {
            if c == b'=' {
                break;
            }
            let Some(v) = TABLE.iter().position(|x| *x == c) else {
                continue;
            };
            acc = (acc << 6) | v as u32;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
            }
        }
        out
    }
}
