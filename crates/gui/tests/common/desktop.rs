//! Wayland 桌面驱动：启动真实 GUI、找窗口、发按键、截图、像素断言。
//!
//! 这是把「手工 `niri msg` + `wtype` + `grim`」抽象成可测试 API 的那一层。
//! 没有 Wayland 会话（CI）时 [`Desktop::open`] 返回 `Err`，调用方直接跳过，
//! 所以这些测试既能本机跑，也不会拖垮无头 CI。
//!
//! 约定：
//! - 窗口按 **子进程 pid** 匹配，绝不按标题匹配（本地可能同时开着别实例）。
//! - 每次发按键前都重新聚焦窗口，避免按键落到用户当前窗口。
//! - 截图用 `grim -t ppm` 全屏后按 niri 给的窗口矩形裁剪，不依赖缩放比。
//! - 测试串行执行（静态互斥锁），否则多个窗口会互相抢焦点。

#![allow(dead_code)]

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::Value as Json;

static GUI_LOCK: Mutex<()> = Mutex::new(());

/// 一个 RGB 帧（P6 PPM，8 bit）。
pub struct Frame {
    pub width: usize,
    pub height: usize,
    /// RGB 顺序，长度 = width * height * 3
    pub rgb: Vec<u8>,
}

impl Frame {
    fn parse_ppm(bytes: &[u8]) -> Result<Frame, String> {
        if !bytes.starts_with(b"P6") {
            return Err("不是 P6 PPM".into());
        }
        let mut idx = 0usize;
        let token = |idx: &mut usize| -> Result<String, String> {
            while *idx < bytes.len() && bytes[*idx].is_ascii_whitespace() {
                *idx += 1;
            }
            let start = *idx;
            while *idx < bytes.len() && !bytes[*idx].is_ascii_whitespace() {
                *idx += 1;
            }
            if start == *idx {
                return Err("PPM 头部提前结束".into());
            }
            Ok(String::from_utf8_lossy(&bytes[start..*idx]).into_owned())
        };

        let magic = token(&mut idx)?;
        if magic != "P6" {
            return Err(format!("不支持的 PPM 类型 {magic}"));
        }
        let width: usize = token(&mut idx)?.parse().map_err(|_| "坏宽度")?;
        let height: usize = token(&mut idx)?.parse().map_err(|_| "坏高度")?;
        let maxval: usize = token(&mut idx)?.parse().map_err(|_| "坏 maxval")?;
        if maxval != 255 {
            return Err(format!("只支持 maxval=255，实际 {maxval}"));
        }
        // 头部最后一个 token 后正好一个空白字节，然后是像素。
        idx += 1;
        let need = width * height * 3;
        let data = bytes
            .get(idx..idx + need)
            .ok_or_else(|| format!("像素数据不足：需要 {need} 字节"))?;
        Ok(Frame {
            width,
            height,
            rgb: data.to_vec(),
        })
    }

    pub fn region(&self, x: i64, y: i64, w: i64, h: i64) -> Frame {
        let x0 = x.clamp(0, self.width as i64) as usize;
        let y0 = y.clamp(0, self.height as i64) as usize;
        let x1 = (x + w).clamp(0, self.width as i64) as usize;
        let y1 = (y + h).clamp(0, self.height as i64) as usize;
        let rw = x1.saturating_sub(x0);
        let rh = y1.saturating_sub(y0);
        let mut rgb = Vec::with_capacity(rw * rh * 3);
        for row in 0..rh {
            let start = ((y0 + row) * self.width + x0) * 3;
            rgb.extend_from_slice(&self.rgb[start..start + rw * 3]);
        }
        Frame {
            width: rw,
            height: rh,
            rgb,
        }
    }

    /// 按百分比切片，方便不关心具体窗口尺寸。
    pub fn region_pct(&self, x: f32, y: f32, w: f32, h: f32) -> Frame {
        let fx = |p: f32, total: usize| ((p / 100.0) * total as f32).round() as i64;
        self.region(
            fx(x, self.width),
            fx(y, self.height),
            fx(w, self.width),
            fx(h, self.height),
        )
    }

    /// 两帧的平均通道差（0..255）。用于判断画面是否在动。
    pub fn mean_abs_diff(&self, other: &Frame) -> f64 {
        if self.rgb.len() != other.rgb.len() || self.rgb.is_empty() {
            return f64::INFINITY;
        }
        let sum: u64 = self
            .rgb
            .iter()
            .zip(&other.rgb)
            .map(|(a, b)| a.abs_diff(*b) as u64)
            .sum();
        sum as f64 / self.rgb.len() as f64
    }

    /// 有颜色的像素占比：max-min 超过阈值才算，纯黑/纯灰面板不算。
    pub fn colorful_fraction(&self, sat_threshold: u8) -> f64 {
        if self.rgb.is_empty() {
            return 0.0;
        }
        let mut hits = 0usize;
        for px in self.rgb.as_chunks::<3>().0 {
            let max = *px.iter().max().unwrap();
            let min = *px.iter().min().unwrap();
            if max - min > sat_threshold {
                hits += 1;
            }
        }
        hits as f64 / (self.rgb.len() / 3) as f64
    }

    /// 亮像素占比（文字/按钮/画面），用来确认不是一整块黑。
    pub fn bright_fraction(&self, threshold: u8) -> f64 {
        if self.rgb.is_empty() {
            return 0.0;
        }
        let hits = self
            .rgb
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|px| px.iter().copied().max().unwrap() > threshold)
            .count();
        hits as f64 / (self.rgb.len() / 3) as f64
    }

    /// 粗略的调色板大小，用来区分「纯色空窗口」和「有内容」。
    pub fn distinct_colors(&self) -> usize {
        let mut seen = std::collections::HashSet::new();
        for px in self.rgb.as_chunks::<3>().0 {
            seen.insert(((px[0] as u32) << 16) | ((px[1] as u32) << 8) | px[2] as u32);
            if seen.len() > 512 {
                break;
            }
        }
        seen.len()
    }

    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let path = path.as_ref();
        let mut f = File::create(path).map_err(|e| format!("写 {} 失败: {e}", path.display()))?;
        write!(f, "P6\n{} {}\n255\n", self.width, self.height).map_err(|e| e.to_string())?;
        f.write_all(&self.rgb).map_err(|e| e.to_string())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Rect {
    pub x: i64,
    pub y: i64,
    pub w: i64,
    pub h: i64,
}

/// 桌面会话句柄（持有串行锁，drop 时恢复原焦点窗口）。
pub struct Desktop {
    _guard: MutexGuard<'static, ()>,
    prev_focus: Option<u64>,
}

impl Desktop {
    /// 没有可用 Wayland 工具链时返回 Err（附带原因），调用方打印后跳过。
    pub fn open() -> Result<Desktop, String> {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return Err("没有 WAYLAND_DISPLAY（无头环境）".into());
        }
        for cmd in ["niri", "grim", "wtype"] {
            if !has_command(cmd) {
                return Err(format!("缺少命令 {cmd}"));
            }
        }
        let windows = niri_windows().map_err(|e| format!("niri msg 不可用: {e}"))?;
        let prev_focus = windows
            .iter()
            .find(|w| w["is_focused"].as_bool() == Some(true))
            .and_then(|w| w["id"].as_u64());

        let guard = GUI_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(Desktop {
            _guard: guard,
            prev_focus,
        })
    }

    /// 启动 `dy-live-gui`，等窗口出现并聚焦。
    pub fn launch(&self, envs: &[(&str, &str)]) -> Result<App, String> {
        let log_path =
            std::env::temp_dir().join(format!("dy-live-gui-test-{}.log", std::process::id()));
        let log = File::create(&log_path).map_err(|e| format!("创建日志失败: {e}"))?;
        let err_log = log.try_clone().map_err(|e| e.to_string())?;

        let mut cmd = Command::new(env!("CARGO_BIN_EXE_dy-live-gui"));
        cmd.envs(envs.iter().copied())
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(err_log));
        let child = cmd.spawn().map_err(|e| format!("启动 GUI 失败: {e}"))?;
        let pid = child.id();

        let mut app = App {
            child: Some(child),
            pid,
            window_id: 0,
            rect: Rect {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            },
            log_path,
        };

        app.window_id = wait_window(pid, Duration::from_secs(20))?;
        app.focus();
        app.rect = wait_geometry(app.window_id, Duration::from_secs(10))?;
        Ok(app)
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        if let Some(id) = self.prev_focus {
            let _ = Command::new("niri")
                .args(["msg", "action", "focus-window", "--id", &id.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

/// 一个正在运行的 GUI 进程。
pub struct App {
    child: Option<Child>,
    pub pid: u32,
    pub window_id: u64,
    pub rect: Rect,
    pub log_path: PathBuf,
}

impl App {
    pub fn focus(&self) {
        let _ = Command::new("niri")
            .args([
                "msg",
                "action",
                "focus-window",
                "--id",
                &self.window_id.to_string(),
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        // 等焦点真的切过去，避免按键打到上一个窗口。
        std::thread::sleep(Duration::from_millis(150));
    }

    /// 发一个 xkb keysym 名（`Return` / `Escape` / `Tab` / `Down` / `d` …）。
    pub fn key(&self, keysym: &str) {
        self.focus();
        let status = Command::new("wtype")
            .args(["-k", keysym])
            .status()
            .unwrap_or_else(|e| panic!("wtype 发送 {keysym} 失败: {e}"));
        assert!(status.success(), "wtype -k {keysym} 退出码 {status}");
    }

    /// 逐字符输入文本。
    pub fn type_text(&self, text: &str) {
        self.focus();
        let status = Command::new("wtype")
            .arg(text)
            .status()
            .unwrap_or_else(|e| panic!("wtype 输入失败: {e}"));
        assert!(status.success(), "wtype 输入退出码 {status}");
    }

    pub fn wait_ms(&self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }

    /// 截当前窗口（全屏 grim + 按 niri 窗口矩形裁剪）。
    pub fn screenshot(&self) -> Result<Frame, String> {
        let path = std::env::temp_dir().join(format!(
            "dy-live-gui-shot-{}-{}.ppm",
            std::process::id(),
            mononow()
        ));
        let status = Command::new("grim")
            .args(["-t", "ppm"])
            .arg(&path)
            .status()
            .map_err(|e| format!("grim 启动失败: {e}"))?;
        if !status.success() {
            return Err(format!("grim 退出码 {status}"));
        }
        let bytes = std::fs::read(&path).map_err(|e| format!("读截图失败: {e}"))?;
        let _ = std::fs::remove_file(&path);
        let full = Frame::parse_ppm(&bytes)?;
        Ok(full.region(self.rect.x, self.rect.y, self.rect.w, self.rect.h))
    }

    /// 一直截到「有色彩的画面」出现（视频第一帧），超时失败。
    pub fn wait_for_video(&self, timeout: Duration) -> Result<Frame, String> {
        let deadline = Instant::now() + timeout;
        let mut last = None;
        while Instant::now() < deadline {
            let frame = self.screenshot()?;
            let colorful = frame
                .region_pct(5.0, 18.0, 90.0, 55.0)
                .colorful_fraction(40);
            if colorful > 0.05 {
                return Ok(frame);
            }
            last = Some((frame, colorful));
            self.wait_ms(300);
        }
        if let Some((frame, colorful)) = last {
            let path = std::env::temp_dir().join("dy-live-gui-timeout.ppm");
            let _ = frame.save(&path);
            return Err(format!(
                "{}s 内没等到视频画面（彩色占比 {:.3}），截图留在 {}，日志 {}",
                timeout.as_secs(),
                colorful,
                path.display(),
                self.log_path.display()
            ));
        }
        Err("没有截到任何画面".into())
    }

    pub fn is_alive(&mut self) -> bool {
        match self.child.as_mut() {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            None => false,
        }
    }

    pub fn log(&self) -> String {
        std::fs::read_to_string(&self.log_path).unwrap_or_default()
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

// ---------------------------------------------------------------- 工具

fn mononow() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn has_command(name: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {name} >/dev/null 2>&1")])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn niri_windows() -> Result<Vec<Json>, String> {
    let out = Command::new("niri")
        .args(["msg", "--json", "windows"])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    let value: Json = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    value
        .as_array()
        .cloned()
        .ok_or_else(|| "niri windows 不是数组".to_string())
}

fn matching_window(pid: u32) -> Option<Json> {
    niri_windows()
        .ok()?
        .into_iter()
        .find(|w| w["pid"].as_u64() == Some(pid as u64))
}

fn wait_window(pid: u32, timeout: Duration) -> Result<u64, String> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Some(w) = matching_window(pid) {
            if let Some(id) = w["id"].as_u64() {
                return Ok(id);
            }
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    Err(format!("{timeout:?} 内没等到 pid {pid} 的窗口"))
}

fn wait_geometry(id: u64, timeout: Duration) -> Result<Rect, String> {
    let deadline = Instant::now() + timeout;
    let mut last = String::from("窗口还没出现在当前视图");
    while Instant::now() < deadline {
        if let Ok(windows) = niri_windows() {
            if let Some(w) = windows.iter().find(|w| w["id"].as_u64() == Some(id)) {
                let layout = &w["layout"];
                let pos = layout
                    .get("tile_pos_in_workspace_view")
                    .and_then(|v| v.as_array())
                    .filter(|a| a.len() == 2);
                let size = w["layout"]["window_size"].as_array();
                if let (Some(pos), Some(size)) = (pos, size) {
                    if pos[0].is_null() {
                        last = "窗口位置是 null（不在当前视图）".into();
                    } else if size.len() == 2 {
                        let off = layout["window_offset_in_tile"].as_array();
                        let ox = off
                            .and_then(|a| a.first())
                            .and_then(|v| v.as_f64())
                            .unwrap_or(0.0);
                        let oy = off
                            .and_then(|a| a.get(1))
                            .and_then(|v| v.as_f64())
                            .unwrap_or(0.0);
                        return Ok(Rect {
                            x: pos[0].as_f64().unwrap_or(0.0) as i64 + ox as i64,
                            y: pos[1].as_f64().unwrap_or(0.0) as i64 + oy as i64,
                            w: size[0].as_u64().unwrap_or(0) as i64,
                            h: size[1].as_u64().unwrap_or(0) as i64,
                        });
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    Err(format!("拿不到窗口几何：{last}"))
}

/// 生成/复用一段 30 秒测试视频。没有 ffmpeg 时返回 None（测试跳过）。
pub fn test_video() -> Option<PathBuf> {
    let path = std::env::temp_dir().join("dy-live-gui-testsrc.mp4");
    if path.exists() {
        return Some(path);
    }
    if !has_command("ffmpeg") {
        return None;
    }
    let status = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=640x360:rate=30",
            "-t",
            "30",
            "-pix_fmt",
            "yuv420p",
            "-c:v",
            "libx264",
        ])
        .arg(&path)
        .status()
        .ok()?;
    status.success().then_some(path)
}

/// 断言失败时把现场截图存下来，报错里给出路径。
pub fn assert_with_shot(app: &App, cond: bool, what: &str) {
    if cond {
        return;
    }
    let path = std::env::temp_dir().join(format!(
        "dy-live-gui-fail-{}-{}.ppm",
        std::process::id(),
        mononow()
    ));
    let saved = app
        .screenshot()
        .and_then(|f| f.save(&path).map(|_| path.clone()))
        .map(|p| p.display().to_string())
        .unwrap_or_else(|e| format!("<截图失败: {e}>"));
    panic!(
        "{what}\n截图: {saved}\nGUI 日志 {}:\n{}",
        app.log_path.display(),
        app.log()
    );
}
