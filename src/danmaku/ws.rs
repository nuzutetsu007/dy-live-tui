//! 抖音弹幕 WebSocket：连接、心跳、ack 与断线重连。
//!
//! 时序移植自 PureLive `packages/live_danmaku/lib/src/sites/douyin.dart`（AGPL-3.0）
//! 与 `socket_connection.dart`：
//! - 连接两个 web IM 边缘，依次轮换；
//! - 连上立刻发 `hb`，之后每 10 秒一次；45 秒没有收到任何帧就重连；
//! - 需要 ack 的帧先回 ack，再上报消息；
//! - 重连等待 1, 2, 2, 3, 3, 4, 4, 5 秒，8 次后放弃。
//!
//! 这里只做 I/O，编解码全在 [`super::protocol`]。

use super::protocol::{self, Args, Event};
use super::sign;
use std::io::ErrorKind;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

/// 8 次重连的等待秒数（PureLive `socketPolicy`）。
const RETRY_DELAYS: [u64; 8] = [1, 2, 2, 3, 3, 4, 4, 5];

/// 单次读超时：用来定期发心跳、检查退出标记。
const POLL: Duration = Duration::from_millis(500);

/// 连接状态，给 UI / 探针显示。
#[derive(Debug, Clone)]
pub enum Status {
    Connecting {
        attempt: usize,
        host: String,
    },
    Connected,
    Retry {
        attempt: usize,
        wait: Duration,
        reason: String,
    },
    GaveUp {
        reason: String,
    },
}

/// 一次回调：状态变化，或一批消息。
#[derive(Debug, Clone)]
pub enum Notice {
    Status(Status),
    Events(Vec<Event>),
}

/// 连接并一直读，直到 `stop`、`deadline` 或重连次数用完。
///
/// `deadline` 为 `None` 表示不限时（TUI 用），靠 `stop` 退出。
pub fn run(
    args: &Args,
    ua: &str,
    deadline: Option<Instant>,
    stop: &AtomicBool,
    emit: &mut dyn FnMut(Notice),
) {
    // 签名在第一次连接前算好，重连沿用（与 3.x 一致）。
    let signature = sign::danmaku_signature(&args.room_id, &args.user_id);
    let mut failures = 0usize;

    loop {
        if stop.load(Ordering::Relaxed) || expired(deadline) {
            return;
        }

        let urls = protocol::endpoints(args, &signature, now_ms(), ua);
        let url = &urls[failures % urls.len()];
        emit(Notice::Status(Status::Connecting {
            attempt: failures + 1,
            host: host_of(url),
        }));

        match connect_once(url, args, ua, deadline, stop, emit) {
            End::Stopped => return,
            End::Lost(reason) => {
                failures += 1;
                if failures > RETRY_DELAYS.len() {
                    emit(Notice::Status(Status::GaveUp { reason }));
                    return;
                }
                let wait = Duration::from_secs(RETRY_DELAYS[failures - 1]);
                emit(Notice::Status(Status::Retry {
                    attempt: failures,
                    wait,
                    reason,
                }));
                if !sleep_unless_stopped(wait, stop, deadline) {
                    return;
                }
            }
        }
    }
}

enum End {
    /// 主动退出（stop / deadline）。
    Stopped,
    /// 连接坏了，可以重试。
    Lost(String),
}

fn connect_once(
    url: &str,
    args: &Args,
    ua: &str,
    deadline: Option<Instant>,
    stop: &AtomicBool,
    emit: &mut dyn FnMut(Notice),
) -> End {
    let Ok(uri) = url.parse::<tungstenite::http::Uri>() else {
        return End::Lost(format!("地址不对: {url}"));
    };
    let mut request = tungstenite::ClientRequestBuilder::new(uri);
    for (name, value) in protocol::headers(args, ua) {
        request = request.with_header(name, value);
    }

    let (mut socket, _) = match tungstenite::connect(request) {
        Ok(pair) => pair,
        Err(e) => return End::Lost(format!("连接失败: {e}")),
    };
    set_timeout(&mut socket, POLL);
    emit(Notice::Status(Status::Connected));

    // 3.x: 连上即视为加入，立刻发一次心跳。
    if let Err(e) = send(&mut socket, protocol::heartbeat()) {
        return End::Lost(e);
    }

    let mut last_hb = Instant::now();
    let mut last_rx = Instant::now();

    loop {
        if stop.load(Ordering::Relaxed) || expired(deadline) {
            let _ = socket.close(None);
            return End::Stopped;
        }

        match socket.read() {
            Ok(Message::Binary(bytes)) => {
                last_rx = Instant::now();
                handle_frame(&bytes, args, &mut socket, emit);
            }
            // 抖音只发二进制，文本按同样字节处理。
            Ok(Message::Text(text)) => {
                last_rx = Instant::now();
                handle_frame(text.as_bytes(), args, &mut socket, emit);
            }
            Ok(Message::Close(_)) => return End::Lost("服务端关闭连接".into()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                return End::Lost("连接已关闭".into())
            }
            Err(e) => return End::Lost(format!("读帧失败: {e}")),
        }

        if last_hb.elapsed() >= protocol::HEARTBEAT {
            if let Err(e) = send(&mut socket, protocol::heartbeat()) {
                return End::Lost(e);
            }
            last_hb = Instant::now();
        }
        if last_rx.elapsed() >= protocol::INACTIVITY {
            return End::Lost("45 秒没有收到数据".into());
        }
    }
}

fn handle_frame(
    bytes: &[u8],
    args: &Args,
    socket: &mut WebSocket<MaybeTlsStream<std::net::TcpStream>>,
    emit: &mut dyn FnMut(Notice),
) {
    let Ok(decoded) = protocol::decode(bytes, &args.room_id) else {
        // 坏帧整帧丢弃，也不回 ack（与 3.x 一致）。
        return;
    };
    if let Some(ack) = decoded.ack {
        let _ = send(socket, ack);
    }
    if !decoded.events.is_empty() {
        emit(Notice::Events(decoded.events));
    }
}

fn send(
    socket: &mut WebSocket<MaybeTlsStream<std::net::TcpStream>>,
    frame: Vec<u8>,
) -> Result<(), String> {
    socket
        .send(Message::Binary(frame.into()))
        .map_err(|e| format!("发送失败: {e}"))
}

/// 读超时让 `read()` 定期返回 `WouldBlock`，好检查心跳和退出标记。
fn set_timeout(socket: &mut WebSocket<MaybeTlsStream<std::net::TcpStream>>, timeout: Duration) {
    match socket.get_mut() {
        MaybeTlsStream::Plain(s) => {
            let _ = s.set_read_timeout(Some(timeout));
            let _ = s.set_write_timeout(Some(timeout));
        }
        MaybeTlsStream::Rustls(s) => {
            let _ = s.sock.set_read_timeout(Some(timeout));
            let _ = s.sock.set_write_timeout(Some(timeout));
        }
        _ => {}
    }
}

/// 分段睡，`stop` 或 `deadline` 到了就提前返回 `false`。
fn sleep_unless_stopped(wait: Duration, stop: &AtomicBool, deadline: Option<Instant>) -> bool {
    let until = Instant::now() + wait;
    while Instant::now() < until {
        if stop.load(Ordering::Relaxed) || expired(deadline) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100).min(wait));
    }
    !stop.load(Ordering::Relaxed) && !expired(deadline)
}

fn expired(deadline: Option<Instant>) -> bool {
    deadline.is_some_and(|d| Instant::now() >= d)
}

fn host_of(url: &str) -> String {
    url.split("://")
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .unwrap_or(url)
        .to_string()
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
