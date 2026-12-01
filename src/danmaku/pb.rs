//! 极简 protobuf 读取器 / 写入器。
//!
//! 移植自 PureLive `packages/live_danmaku/lib/src/codec/protobuf.dart`（AGPL-3.0）。
//! 抖音弹幕只用到十来个字段，不需要 schema 和代码生成，所以按 wire 读取，
//! 未知字段直接跳过。

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Varint(u64),
    Bytes(Vec<u8>),
    Fixed32(u32),
    Fixed64(u64),
}

#[derive(Debug, Clone, Default)]
pub struct Message {
    fields: Vec<(u32, Value)>,
}

/// 读取一个 protobuf 消息。截断、字段号 0、wire type 6/7、不成对的 group 都算坏帧。
pub fn decode(data: &[u8]) -> Result<Message, String> {
    let mut reader = Reader { data, pos: 0 };
    let mut fields = Vec::new();
    while reader.pos < data.len() {
        let tag = reader.varint()?;
        let number = (tag >> 3) as u32;
        let wire = (tag & 7) as u8;
        if number == 0 {
            return Err("protobuf 字段号为 0".into());
        }
        let value = match wire {
            0 => Value::Varint(reader.varint()?),
            1 => Value::Fixed64(reader.fixed64()?),
            2 => {
                let len = reader.varint()?;
                if len > i32::MAX as u64 {
                    return Err("protobuf 长度超出 int32".into());
                }
                let len = len as usize;
                if reader.pos + len > data.len() {
                    return Err("protobuf 长度越界".into());
                }
                let bytes = data[reader.pos..reader.pos + len].to_vec();
                reader.pos += len;
                Value::Bytes(bytes)
            }
            3 => {
                // start group：跳到配对的 end group
                reader.skip_group()?;
                continue;
            }
            4 => return Err("protobuf group 结束没有开始".into()),
            5 => Value::Fixed32(reader.fixed32()?),
            _ => return Err("protobuf wire type 6/7".into()),
        };
        fields.push((number, value));
    }
    Ok(Message { fields })
}

impl Message {
    /// 最后一个 varint（字段用了别的 wire type 时当作未知字段，与 3.x 运行时一致）。
    fn last_varint(&self, number: u32) -> Option<u64> {
        self.fields.iter().rev().find_map(|(n, v)| match v {
            Value::Varint(x) if *n == number => Some(*x),
            _ => None,
        })
    }

    fn last_bytes(&self, number: u32) -> Option<&[u8]> {
        self.fields.iter().rev().find_map(|(n, v)| match v {
            Value::Bytes(b) if *n == number => Some(b.as_slice()),
            _ => None,
        })
    }

    /// 最后一个 varint，按 i64 解释（3.x 的 `Int64.toInt()`）。
    pub fn integer(&self, number: u32) -> Option<i64> {
        self.last_varint(number).map(|v| v as i64)
    }

    /// 最后一个 varint，按无符号解释。
    pub fn unsigned(&self, number: u32) -> Option<u64> {
        self.last_varint(number)
    }

    /// bool：低 32 位非 0。
    pub fn flag(&self, number: u32) -> bool {
        (self.unsigned(number).unwrap_or(0) & 0xffff_ffff) != 0
    }

    pub fn bytes(&self, number: u32) -> Option<&[u8]> {
        self.last_bytes(number)
    }

    pub fn string(&self, number: u32) -> Option<String> {
        self.bytes(number)
            .map(|b| String::from_utf8_lossy(b).into_owned())
    }

    /// 单个消息字段：多次出现时按顺序拼起来再读（protobuf 的 merge 语义）。
    pub fn message(&self, number: u32) -> Option<Message> {
        self.try_message(number).ok().flatten()
    }

    /// 同 [`Message::message`]，但坏数据返回错误。
    pub fn try_message(&self, number: u32) -> Result<Option<Message>, String> {
        let parts: Vec<&[u8]> = self
            .fields
            .iter()
            .filter(|(n, v)| *n == number && matches!(v, Value::Bytes(_)))
            .filter_map(|(_, v)| match v {
                Value::Bytes(b) => Some(b.as_slice()),
                _ => None,
            })
            .collect();
        match parts.len() {
            0 => Ok(None),
            1 => decode(parts[0]).map(Some),
            _ => {
                let joined: Vec<u8> = parts.concat();
                decode(&joined).map(Some)
            }
        }
    }

    /// 重复消息字段：每次出现各读一个，任何一个坏掉都返回错误。
    pub fn try_messages(&self, number: u32) -> Result<Vec<Message>, String> {
        self.fields
            .iter()
            .filter(|(n, v)| *n == number && matches!(v, Value::Bytes(_)))
            .map(|(_, v)| match v {
                Value::Bytes(b) => decode(b),
                _ => unreachable!(),
            })
            .collect()
    }

    /// 无符号十进制字符串（`u64` 的完整范围）。
    pub fn unsigned_string(&self, number: u32) -> String {
        self.unsigned(number).unwrap_or(0).to_string()
    }
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn varint(&mut self) -> Result<u64, String> {
        let mut result = 0u64;
        for shift in (0..70).step_by(7) {
            if self.pos >= self.data.len() {
                return Err("protobuf varint 截断".into());
            }
            let byte = self.data[self.pos];
            self.pos += 1;
            result |= ((byte & 0x7f) as u64) << shift;
            if byte < 0x80 {
                return Ok(result);
            }
        }
        Err("protobuf varint 超过 10 字节".into())
    }

    fn fixed32(&mut self) -> Result<u32, String> {
        if self.pos + 4 > self.data.len() {
            return Err("protobuf fixed32 截断".into());
        }
        let v = u32::from_le_bytes(self.data[self.pos..self.pos + 4].try_into().unwrap());
        self.pos += 4;
        Ok(v)
    }

    fn fixed64(&mut self) -> Result<u64, String> {
        if self.pos + 8 > self.data.len() {
            return Err("protobuf fixed64 截断".into());
        }
        let v = u64::from_le_bytes(self.data[self.pos..self.pos + 8].try_into().unwrap());
        self.pos += 8;
        Ok(v)
    }

    fn skip_group(&mut self) -> Result<(), String> {
        let mut depth = 1;
        while depth > 0 {
            let tag = self.varint()?;
            match (tag & 7) as u8 {
                0 => {
                    self.varint()?;
                }
                1 => {
                    self.fixed64()?;
                }
                2 => {
                    let len = self.varint()? as usize;
                    if self.pos + len > self.data.len() {
                        return Err("protobuf 长度越界".into());
                    }
                    self.pos += len;
                }
                3 => depth += 1,
                4 => depth -= 1,
                5 => {
                    self.fixed32()?;
                }
                _ => return Err("protobuf wire type 6/7".into()),
            }
        }
        Ok(())
    }
}

/// 只写抖音需要的三种字段。
#[derive(Debug, Default)]
pub struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn finish(self) -> Vec<u8> {
        self.buf
    }

    fn tag(&mut self, number: u32, wire: u8) {
        self.varint(((number << 3) | wire as u32) as u64);
    }

    fn varint(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.buf.push((v as u8 & 0x7f) | 0x80);
            v >>= 7;
        }
        self.buf.push(v as u8);
    }

    pub fn integer(&mut self, number: u32, v: u64) {
        self.tag(number, 0);
        self.varint(v);
    }

    pub fn bytes(&mut self, number: u32, data: &[u8]) {
        self.tag(number, 2);
        self.varint(data.len() as u64);
        self.buf.extend_from_slice(data);
    }

    pub fn string(&mut self, number: u32, s: &str) {
        self.bytes(number, s.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let mut w = Writer::new();
        w.integer(2, 42);
        w.string(7, "ack");
        w.string(8, "");
        let msg = decode(&w.finish()).unwrap();
        assert_eq!(msg.integer(2), Some(42));
        assert_eq!(msg.string(7).as_deref(), Some("ack"));
        assert_eq!(msg.string(8).as_deref(), Some(""));
    }

    #[test]
    fn repeated_message_merges() {
        // 同一个消息字段出现两次：拼起来读
        let mut inner1 = Writer::new();
        inner1.string(1, "a");
        let mut inner2 = Writer::new();
        inner2.string(3, "b");
        let mut outer = Writer::new();
        outer.bytes(1, &inner1.finish());
        outer.bytes(1, &inner2.finish());
        let msg = decode(&outer.finish()).unwrap();
        let merged = msg.message(1).unwrap();
        assert_eq!(merged.string(1).as_deref(), Some("a"));
        assert_eq!(merged.string(3).as_deref(), Some("b"));
    }

    #[test]
    fn bad_wire_types() {
        assert!(decode(&[0x0e]).is_err()); // 字段 1, wire 6
        assert!(decode(&[0x00]).is_err()); // 字段号 0
        assert!(decode(&[0x0a, 0x05, 0x00]).is_err()); // 长度越界
    }
}
