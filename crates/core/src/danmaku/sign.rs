//! 抖音弹幕连接的 `signature`（X-Bogus 风格）。
//!
//! 移植自 PureLive `packages/live_core/lib/src/sites/douyin/douyin_sign.dart`
//! （AGPL-3.0）的 `danmakuSignature` / `xBogus` / `_rc4`，算法与字符表逐位一致。
//! 与 `abogus.rs` 无关：a_bogus 用 SM3，这里只用到 MD5。
//!
//! 签名 = xBogus(md5(固定顺序的 13 个参数))，输出固定 16 个字符，
//! 字符表里含 `+` 和 `/`，拼进 URL 时必须 percent-encode。

use md5::{Digest, Md5};

/// X-Bogus 的 base64 字符表（与 a_bogus 的两张表都不同）
const ALPHABET: &[u8; 64] = b"Dkdpgh4ZKsQB80/Mfvw36XI1R25+WUAlEi7NLboqYTOPuzmFjJnryx9HVGcaStCe";

/// 本场直播的弹幕签名。
pub fn danmaku_signature(room_id: &str, user_unique_id: &str) -> String {
    let stub = format!(
        "live_id=1,aid=6383,version_code=180800,webcast_sdk_version=1.0.15,\
         room_id={room_id},sub_room_id=,sub_channel_id=,did_rule=3,\
         user_unique_id={user_unique_id},device_platform=web,device_type=,ac=,identity=audience"
    );
    x_bogus(&md5_hex(stub.as_bytes()), 1)
}

/// `xBogus`：随机字节由 [`random_pair`] 取。
pub fn x_bogus(ms_stub: &str, counter: u8) -> String {
    let (r1, r2) = random_pair();
    x_bogus_with(ms_stub, counter, r1, r2)
}

/// 固定随机字节的版本，测试用。
fn x_bogus_with(ms_stub: &str, counter: u8, r1: u8, r2: u8) -> String {
    let stub = parse_hex32(ms_stub).expect("ms_stub 必须是 32 个十六进制字符");
    let digest = md5_bytes(&stub);

    let mut payload = [
        counter & 0x3f,
        0,
        1,
        0x0e,
        0x45,
        0x3f,
        digest[14],
        digest[15],
        r2,
        0,
    ];
    for i in 0..9 {
        payload[9] ^= payload[i];
    }

    let encrypted = rc4(&[r2], &payload);
    let mut bytes = Vec::with_capacity(12);
    bytes.push(0x40 | (r1 & 0x1f));
    bytes.push(r2);
    bytes.extend_from_slice(&encrypted);

    let mut out = String::with_capacity(16);
    for chunk in bytes.as_chunks::<3>().0 {
        let n = (chunk[0] as u32) << 16 | (chunk[1] as u32) << 8 | chunk[2] as u32;
        for j in 0..4 {
            out.push(ALPHABET[((n >> (18 - 6 * j)) & 0x3f) as usize] as char);
        }
    }
    out
}

/// 19 位访客号（`user_unique_id`）：`7` + 3–9 + 17 位数字。
pub fn visitor_id() -> String {
    let mut buf = [0u8; 18];
    if getrandom::getrandom(&mut buf).is_err() {
        // 兜底：时间戳混入，够用即可（不是安全用途）
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        for (i, b) in buf.iter_mut().enumerate() {
            *b = (nanos >> ((i % 8) * 8)) as u8;
        }
    }
    let mut s = String::with_capacity(19);
    s.push('7');
    s.push(char::from(b'3' + buf[0] % 7));
    for b in &buf[1..] {
        s.push(char::from(b'0' + b % 10));
    }
    s
}

/// `(random1, random2)`：`0..256` / `0..255`，与 Dart 的两次 `nextInt` 对齐。
fn random_pair() -> (u8, u8) {
    let mut buf = [0u8; 2];
    if getrandom::getrandom(&mut buf).is_err() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        buf = [(nanos & 0xff) as u8, ((nanos >> 8) & 0xff) as u8];
    }
    (buf[0], buf[1] % 255)
}

fn parse_hex32(s: &str) -> Option<[u8; 16]> {
    if s.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn md5_bytes(data: &[u8]) -> [u8; 16] {
    let mut hasher = Md5::new();
    hasher.update(data);
    hasher.finalize().into()
}

fn md5_hex(data: &[u8]) -> String {
    let digest = md5_bytes(data);
    let mut s = String::with_capacity(32);
    for b in digest {
        s.push(char::from_digit((b >> 4) as u32, 16).unwrap());
        s.push(char::from_digit((b & 0xf) as u32, 16).unwrap());
    }
    s
}

/// 标准 RC4（与 `abogus.rs` 里的实现等价）。
fn rc4(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut s: [u8; 256] = std::array::from_fn(|i| i as u8);
    let mut j = 0usize;
    for i in 0..256 {
        let k = if key.is_empty() {
            0
        } else {
            key[i % key.len()]
        };
        j = (j + s[i] as usize + k as usize) % 256;
        s.swap(i, j);
    }
    let mut out = Vec::with_capacity(data.len());
    let (mut i, mut j) = (0usize, 0usize);
    for &byte in data {
        i = (i + 1) % 256;
        j = (j + s[i] as usize) % 256;
        s.swap(i, j);
        out.push(byte ^ s[(s[i] as usize + s[j] as usize) % 256]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 与 PureLive `douyin_site_test.dart:330-345` 相同的向量。
    #[test]
    fn danmaku_signature_vectors() {
        let cases = [
            (
                "7687741736843512602",
                "7312345678901234567",
                0,
                0,
                "fDpl4KiMGENF3YOy",
            ),
            (
                "7687741736843512602",
                "7312345678901234567",
                255,
                254,
                "1eVnhJc1lIUrcoJk",
            ),
            (
                "7382735338101328680",
                "7273033021933946427",
                31,
                100,
                "19wv2GETf0Rijd7D",
            ),
            ("1", "7300000000000000000", 200, 17, "wk407jV2/WLa1rdA"),
        ];
        for (room, user, r1, r2, want) in cases {
            let stub = format!(
                "live_id=1,aid=6383,version_code=180800,webcast_sdk_version=1.0.15,\
                 room_id={room},sub_room_id=,sub_channel_id=,did_rule=3,\
                 user_unique_id={user},device_platform=web,device_type=,ac=,identity=audience"
            );
            let got = x_bogus_with(&md5_hex(stub.as_bytes()), 1, r1, r2);
            assert_eq!(got, want, "room={room} user={user} r1={r1} r2={r2}");
        }
    }

    #[test]
    fn x_bogus_vector() {
        // PureLive: xBogus('d41d8cd98f00b204e9800998ecf8427e', counter: 2)
        assert_eq!(
            x_bogus_with("d41d8cd98f00b204e9800998ecf8427e", 2, 5, 77),
            "v6ytTiUdP8gEsplH"
        );
    }

    #[test]
    fn visitor_id_shape() {
        for _ in 0..20 {
            let id = visitor_id();
            assert_eq!(id.len(), 19);
            assert!(id.starts_with('7'));
            let second = id.as_bytes()[1];
            assert!((b'3'..=b'9').contains(&second));
            assert!(id.bytes().all(|b| b.is_ascii_digit()));
        }
    }
}
