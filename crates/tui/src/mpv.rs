//! mpv IPC 与弹幕叠加层。
//!
//! mpv 用 `--input-ipc-server` 开一个 Unix socket，我们通过它发
//! `osd-overlay` 命令，把聊天记录画在视频左下角（ASS 格式，mpv 负责缩放）。
//!
//! 注意：overlay 的生命周期跟 IPC 连接绑定——连接断了 overlay 立刻消失，
//! 所以连接要一直开着，直到 mpv 退出。

use dy_live_core::danmaku::protocol::{self, Event};
use dy_live_core::danmaku::ws::{self, Notice};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 虚拟画布（PlayRes）。mpv 会按窗口缩放，不用关心实际分辨率。
const RES_X: u32 = 1280;
const RES_Y: u32 = 720;
const MARGIN: i32 = 30;
const LINE_H: i32 = 38;
const FONT_SIZE: u32 = 30;
const MAX_LINES: usize = 8;

/// 播放并挂上弹幕叠加层（`danmaku` 为 `None` 时就是普通播放）。
pub fn play(
    url: &str,
    title: &str,
    danmaku: Option<protocol::Args>,
) -> std::io::Result<ExitStatus> {
    let socket = socket_path();
    let _ = std::fs::remove_file(&socket);

    let mut cmd = Command::new("mpv");
    cmd.arg("--ytdl=no")
        .arg(format!("--force-media-title={title}"))
        .arg(format!("--input-ipc-server={}", socket.display()));
    // 调试 / 特殊环境用：DY_LIVE_MPV_ARGS="--vo=null --length=10"
    if let Ok(extra) = std::env::var("DY_LIVE_MPV_ARGS") {
        cmd.args(extra.split_whitespace());
    }
    let mut child = cmd.arg(url).spawn()?;

    let stop = Arc::new(AtomicBool::new(false));
    let mut threads = Vec::new();

    if let Some(args) = danmaku {
        match Ipc::connect(&socket, Duration::from_secs(3)) {
            Ok(ipc) => {
                let (tx, rx) = mpsc::channel();
                let ws_stop = stop.clone();
                threads.push(std::thread::spawn(move || {
                    ws::run(
                        &args,
                        protocol::HANDSHAKE_UA,
                        None,
                        &ws_stop,
                        &mut |notice| {
                            let _ = tx.send(notice);
                        },
                    );
                }));
                let render_stop = stop.clone();
                threads.push(std::thread::spawn(move || {
                    render_loop(ipc, rx, render_stop);
                }));
            }
            Err(e) => eprintln!("弹幕：连不上 mpv IPC（{e}），这次不显示弹幕"),
        }
    }

    let status = child.wait()?;
    stop.store(true, Ordering::Relaxed);
    for t in threads {
        let _ = t.join();
    }
    let _ = std::fs::remove_file(&socket);
    Ok(status)
}

fn socket_path() -> PathBuf {
    // Unix socket 路径上限 108 字节，保持短。
    std::env::temp_dir().join(format!("dy-live-tui-{}.sock", std::process::id()))
}

/// 一行 mpv IPC 客户端。只发命令，回包由 `spawn_drain` 丢掉。
struct Ipc {
    stream: UnixStream,
}

impl Ipc {
    fn connect(path: &Path, wait: Duration) -> std::io::Result<Self> {
        let until = Instant::now() + wait;
        loop {
            match UnixStream::connect(path) {
                Ok(stream) => return Ok(Self { stream }),
                Err(e) => {
                    if Instant::now() >= until {
                        return Err(e);
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
    }

    fn send(&mut self, command: Value) -> std::io::Result<()> {
        let mut line = serde_json::to_string(&command)?;
        line.push('\n');
        self.stream.write_all(line.as_bytes())?;
        self.stream.flush()
    }

    fn overlay(&mut self, ass: &str) -> std::io::Result<()> {
        // mpv 只认位置参数（命名参数形式会报 incompatible type）。
        if std::env::var_os("DY_LIVE_DEBUG").is_some() {
            eprintln!("[danmaku] overlay {} 字节", ass.len());
            let _ = std::fs::write(std::env::temp_dir().join("dy-live-overlay.ass"), ass);
        }
        self.send(json!({
            "command": ["osd-overlay", 1, "ass-events", ass, RES_X, RES_Y, 1]
        }))
    }

    fn clear(&mut self) -> std::io::Result<()> {
        self.send(json!({"command": ["osd-overlay", 1, "none", "", 0, 0, 1]}))
    }

    /// 后台把回包读掉，免得管道缓冲区塞满；mpv 报错时打到 stderr。
    fn drain(&self) -> std::io::Result<()> {
        let stream = self.stream.try_clone()?;
        std::thread::spawn(move || {
            let reader = BufReader::new(stream);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                if let Ok(value) = serde_json::from_str::<Value>(&line) {
                    if let Some(error) = value.get("error").and_then(Value::as_str) {
                        if error != "success" {
                            eprintln!("mpv: {error} ({line})");
                        }
                    }
                }
            }
        });
        Ok(())
    }
}

fn render_loop(mut ipc: Ipc, rx: mpsc::Receiver<Notice>, stop: Arc<AtomicBool>) {
    let _ = ipc.drain();
    let mut overlay = Overlay::default();
    let mut last_send = Instant::now() - Duration::from_secs(1);

    loop {
        let mut dirty = false;
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(notice) => {
                dirty |= overlay.apply(notice);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        while let Ok(notice) = rx.try_recv() {
            dirty |= overlay.apply(notice);
        }

        if stop.load(Ordering::Relaxed) {
            let _ = ipc.clear();
            return;
        }
        // 弹幕刷屏时最多每 120ms 重画一次。
        if dirty && last_send.elapsed() >= Duration::from_millis(120) {
            if ipc.overlay(&overlay.render()).is_err() {
                return;
            }
            last_send = Instant::now();
        }
    }
    let _ = ipc.clear();
}

/// 左下角的聊天记录 + 左上角的在线人数。
#[derive(Default)]
struct Overlay {
    lines: VecDeque<Line>,
    online: Option<u64>,
}

struct Line {
    user: String,
    text: String,
    color: u32,
}

impl Overlay {
    /// 返回是否改动了显示内容。
    fn apply(&mut self, notice: Notice) -> bool {
        match notice {
            Notice::Status(_) => false,
            Notice::Events(events) => {
                for event in events {
                    match event {
                        Event::Chat { user, text, .. } => {
                            if text.trim().is_empty() {
                                continue;
                            }
                            self.lines.push_back(Line {
                                color: user_color(&user),
                                user,
                                text,
                            });
                            while self.lines.len() > MAX_LINES {
                                self.lines.pop_front();
                            }
                        }
                        Event::Gift {
                            user, name, count, ..
                        } => {
                            let name = if name.is_empty() {
                                "礼物".to_string()
                            } else {
                                name
                            };
                            let who = if user.is_empty() {
                                "有人".to_string()
                            } else {
                                user
                            };
                            self.lines.push_back(Line {
                                user: who,
                                text: format!("送出 {name} ×{count}"),
                                color: 0xFCD34D,
                            });
                            while self.lines.len() > MAX_LINES {
                                self.lines.pop_front();
                            }
                        }
                        Event::Online(value) => self.online = Some(value),
                    }
                }
                true
            }
        }
    }

    fn render(&self) -> String {
        let mut out = String::new();

        if let Some(n) = self.online {
            out.push_str(&format!(
                "{{\\an7\\pos({MARGIN},{MARGIN})\\fs26\\bord2\\shad1\\c{WHITE}}}在线 {}",
                count_text(n)
            ));
            out.push('\n');
        }

        let bottom = RES_Y as i32 - MARGIN;
        for (i, line) in self.lines.iter().rev().enumerate() {
            let y = bottom - i as i32 * LINE_H;
            out.push_str(&format!(
                "{{\\an1\\pos({MARGIN},{y})\\fs{FONT_SIZE}\\bord2\\shad0\\c{WHITE}}}"
            ));
            if line.user.is_empty() {
                out.push_str(&escape_ass(&line.text));
            } else {
                out.push_str(&format!(
                    "{{\\c{}}} {}{{\\c{WHITE}}}：{}",
                    ass_color(line.color),
                    escape_ass(&line.user),
                    escape_ass(&line.text)
                ));
            }
            out.push('\n');
        }
        out
    }
}

const WHITE: &str = "&HFFFFFF&";

fn ass_color(rgb: u32) -> String {
    format!(
        "&H{:02X}{:02X}{:02X}&",
        rgb & 0xff,
        (rgb >> 8) & 0xff,
        (rgb >> 16) & 0xff
    )
}

/// ASS 里 `{` `}` 会开/关标签块，换行用 `\N`。
fn escape_ass(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('{', "\\{")
        .replace('}', "\\}")
        .replace(['\r', '\n'], " ")
}

/// 昵称 → 固定颜色，同一个人每次一样。
fn user_color(user: &str) -> u32 {
    const PALETTE: [u32; 8] = [
        0x7DD3FC, 0xFCA5A5, 0xFCD34D, 0x86EFAC, 0xC4B5FD, 0xFDA4AF, 0x67E8F9, 0xFDE68A,
    ];
    if user.is_empty() {
        return 0xFFFFFF;
    }
    let mut hash = 2166136261u32;
    for b in user.bytes() {
        hash ^= b as u32;
        hash = hash.wrapping_mul(16777619);
    }
    PALETTE[(hash as usize) % PALETTE.len()]
}

/// 在线人数：上万时用 `1.2万`，省地方。
fn count_text(n: u64) -> String {
    if n >= 10_000 {
        format!("{:.1}万", n as f64 / 10_000.0)
    } else {
        n.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ass_colors_are_bgr() {
        assert_eq!(ass_color(0x7DD3FC), "&HFCD37D&");
        assert_eq!(ass_color(0xFFFFFF), WHITE);
    }

    #[test]
    fn braces_are_escaped() {
        assert_eq!(escape_ass("{foo}"), "\\{foo\\}");
        assert_eq!(escape_ass("a\nb"), "a b");
    }

    #[test]
    fn keeps_last_lines() {
        let mut overlay = Overlay::default();
        for i in 0..20 {
            overlay.apply(Notice::Events(vec![Event::Chat {
                user: format!("u{i}"),
                user_id: "1".into(),
                text: format!("m{i}"),
                id: String::new(),
                at_ms: None,
            }]));
        }
        assert_eq!(overlay.lines.len(), MAX_LINES);
        assert_eq!(overlay.lines.back().unwrap().text, "m19");
        assert_eq!(overlay.lines.front().unwrap().text, "m12");
    }

    #[test]
    fn renders_online_and_chat() {
        let mut overlay = Overlay::default();
        overlay.apply(Notice::Events(vec![
            Event::Online(59_180),
            Event::Chat {
                user: "观众".into(),
                user_id: "1".into(),
                text: "你好".into(),
                id: String::new(),
                at_ms: None,
            },
        ]));
        let ass = overlay.render();
        assert!(ass.contains("在线 5.9万"));
        assert!(ass.contains("观众"));
        assert!(ass.contains("你好"));
        assert!(ass.contains("\\an1\\pos(30,690)"));
    }

    #[test]
    fn count_text_scales() {
        assert_eq!(count_text(9_999), "9999");
        assert_eq!(count_text(59_180), "5.9万");
    }
}
