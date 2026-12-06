//! libmpv 内嵌播放：rsmpv 软件渲染 → `RenderImage`。
//!
//! - 解码在 mpv 内部（可 `hwdec=auto-safe`）。
//! - 画面用软件 render API 回读到 CPU（BGRA），再交给 GPUI 上传纹理。
//! - 渲染线程负责 `update` / `render_software`，GPUI 线程只取最新一帧。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use gpui_kit::RenderImage;
use image::{Frame, RgbaImage};
use rsmpv::render::{OwnedRenderContext, SwPixelFormat};
use rsmpv::{Event, Format, Mpv, PropertyData};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 播放器共享状态（渲染线程写，UI 线程读）。
#[derive(Clone, Debug, Default)]
pub struct PlayerState {
    pub pause: bool,
    pub time_pos: f64,
    pub duration: f64,
    pub volume: f64,
    pub mute: bool,
    pub buffering: bool,
    pub ended: bool,
    pub error: Option<String>,
    pub width: i32,
    pub height: i32,
    pub file_loaded: bool,
}

struct SharedFrame {
    data: Vec<u8>,
    width: i32,
    height: i32,
}

#[derive(Default)]
struct FrameSink {
    slot: Mutex<Option<SharedFrame>>,
}

impl FrameSink {
    fn take(&self) -> Option<SharedFrame> {
        lock(&self.slot).take()
    }

    /// 放一帧进去，同时把上一帧没人取的缓冲还回来复用。
    fn publish(&self, data: Vec<u8>, width: i32, height: i32) -> Option<Vec<u8>> {
        let mut slot = lock(&self.slot);
        let old = slot.take();
        *slot = Some(SharedFrame {
            data,
            width,
            height,
        });
        old.map(|frame| frame.data)
    }
}

#[derive(Default)]
struct Wake {
    flag: Mutex<bool>,
    cv: Condvar,
}

impl Wake {
    fn notify(&self) {
        *lock(&self.flag) = true;
        self.cv.notify_one();
    }

    fn wait(&self, timeout: Duration) {
        let mut flag = lock(&self.flag);
        if !*flag {
            let (guard, _) = self
                .cv
                .wait_timeout(flag, timeout)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            flag = guard;
        }
        *flag = false;
    }
}

pub struct Player {
    /// 必须在 `mpv` 之前声明：drop 时先释放渲染器，再终止播放器。
    /// 字段本身只在构造时使用，保留它是为了生命周期/析构顺序。
    #[allow(dead_code)]
    render: Arc<Mutex<OwnedRenderContext>>,
    mpv: Arc<Mpv>,
    sink: Arc<FrameSink>,
    state: Arc<Mutex<PlayerState>>,
    wake: Arc<Wake>,
    stop: Arc<AtomicBool>,
    /// 目标渲染尺寸（打包 `w << 32 | h`，0 = 按源分辨率）。
    ///
    /// mpv 的软件渲染是按目标像素数算的，按窗口实际显示尺寸降采样能省掉
    /// 大量缩放/回读/上传开销；GPUI 那边再放大到视频区域。
    target: Arc<AtomicU64>,
    thread: Option<JoinHandle<()>>,
    pub title: String,
    pub url: String,
}

impl Player {
    pub fn new(url: String, title: String) -> Result<Self, String> {
        Self::build(url, title, false)
    }

    /// 无头自检用：禁用音频输出，避免 CI 没有声卡时初始化失败。
    pub fn new_probe(url: String) -> Result<Self, String> {
        Self::build(url, "probe".into(), true)
    }

    fn build(url: String, title: String, audio_null: bool) -> Result<Self, String> {
        let mut builder = Mpv::builder().map_err(|err| format!("创建 mpv 失败: {err}"))?;
        if audio_null {
            builder = builder
                .set_property("ao", "null")
                .map_err(|err| format!("设置 ao 失败: {err}"))?;
        }
        for (name, value) in [
            ("vo", "libmpv"),
            ("hwdec", "auto-safe"),
            ("keep-open", "no"),
            ("cache", "yes"),
            ("cache-secs", "10"),
            ("demuxer-max-bytes", "256MiB"),
            ("osc", "no"),
            ("osd-level", "0"),
            ("input-default-bindings", "no"),
            ("audio-display", "no"),
        ] {
            builder = builder
                .set_property(name, value)
                .map_err(|err| format!("设置 {name} 失败: {err}"))?;
        }
        let mpv = Arc::new(
            builder
                .build()
                .map_err(|err| format!("初始化 mpv 失败: {err}"))?,
        );

        // 软件渲染要把 1080p 缩到窗口大小，默认 lanczos 在这个路径上很贵；
        // 直播画面用 bilinear 足够，能省掉一大截 CPU。属性不存在就跳过。
        for (name, value) in [
            ("scale", "bilinear"),
            ("dscale", "bilinear"),
            ("cscale", "bilinear"),
            ("sws-fast", "yes"),
        ] {
            let _ = mpv.set_property(name, value);
        }

        let volume = mpv.get_property::<f64>("volume").unwrap_or(100.0);
        let state = Arc::new(Mutex::new(PlayerState {
            volume,
            ..Default::default()
        }));

        let render = Arc::new(Mutex::new(
            OwnedRenderContext::new_software(Arc::clone(&mpv))
                .map_err(|err| format!("创建渲染上下文失败: {err}"))?,
        ));

        let sink = Arc::new(FrameSink::default());
        let wake = Arc::new(Wake::default());
        let stop = Arc::new(AtomicBool::new(false));
        let target = Arc::new(AtomicU64::new(0));

        {
            let wake = Arc::clone(&wake);
            lock(&render).set_update_callback(move || wake.notify());
        }

        for (userdata, name, format) in [
            (1, "pause", Format::Flag),
            (2, "time-pos", Format::Double),
            (3, "duration", Format::Double),
            (4, "volume", Format::Double),
            (5, "mute", Format::Flag),
            (6, "paused-for-cache", Format::Flag),
            (7, "eof-reached", Format::Flag),
        ] {
            let _ = mpv.observe_property(userdata, name, format);
        }

        let thread = {
            let mpv = Arc::clone(&mpv);
            let render = Arc::clone(&render);
            let sink = Arc::clone(&sink);
            let state = Arc::clone(&state);
            let wake = Arc::clone(&wake);
            let stop = Arc::clone(&stop);
            let target = Arc::clone(&target);
            std::thread::Builder::new()
                .name("mpv-render".into())
                .spawn(move || render_loop(mpv, render, sink, state, wake, stop, target))
                .map_err(|err| format!("启动渲染线程失败: {err}"))?
        };

        let player = Self {
            render,
            mpv,
            sink,
            state,
            wake,
            stop,
            target,
            thread: Some(thread),
            title,
            url: url.clone(),
        };
        player
            .mpv
            .command(&["loadfile", &url])
            .map_err(|err| format!("打开直播流失败: {err}"))?;
        Ok(player)
    }

    pub fn snapshot(&self) -> PlayerState {
        lock(&self.state).clone()
    }

    pub fn status_line(&self) -> String {
        let st = lock(&self.state);
        if let Some(err) = &st.error {
            return format!("播放错误：{err}");
        }
        if st.ended {
            return "播放结束（可以重连）".into();
        }
        let mut out = String::new();
        if st.pause {
            out.push_str("已暂停");
        } else if st.buffering {
            out.push_str("缓冲中");
        } else {
            out.push_str("播放中");
        }
        out.push_str(&format!(" · {}", fmt_time(st.time_pos)));
        if st.width > 0 && st.height > 0 {
            out.push_str(&format!(" · {}x{}", st.width, st.height));
        }
        if st.mute {
            out.push_str(" · 静音");
        } else {
            out.push_str(&format!(" · 音量 {:.0}", st.volume));
        }
        out
    }

    pub fn is_running(&self) -> bool {
        let st = lock(&self.state);
        !st.ended && st.error.is_none()
    }

    /// 取最新一帧，转成 GPUI 的 `RenderImage`（BGRA）。
    pub fn take_frame(&self) -> Option<Arc<RenderImage>> {
        let frame = self.sink.take()?;
        if frame.width <= 0 || frame.height <= 0 {
            return None;
        }
        let buffer = RgbaImage::from_raw(frame.width as u32, frame.height as u32, frame.data)?;
        Some(Arc::new(RenderImage::new(vec![Frame::new(buffer)])))
    }

    /// 告诉播放器视频区域实际占多少像素（窗口逻辑尺寸）。
    ///
    /// 渲染线程会把软件渲染的分辨率压到不超过这个尺寸：窗口只显示 300px 宽时
    /// 没必要回读 1080px，缩放、回读、纹理上传都按平方级省下来。
    pub fn set_display_size(&self, width: f32, height: f32) {
        if !width.is_finite() || !height.is_finite() {
            return;
        }
        let w = width.round().clamp(1.0, 4096.0) as u32;
        let h = height.round().clamp(1.0, 4096.0) as u32;
        self.target
            .store(((w as u64) << 32) | h as u64, Ordering::Relaxed);
    }

    pub fn toggle_pause(&self) {
        let pause = {
            let mut st = lock(&self.state);
            st.pause = !st.pause;
            st.pause
        };
        let _ = self.mpv.set_property("pause", pause);
        if !pause {
            self.mute_wake();
        }
    }

    pub fn toggle_mute(&self) {
        let mute = {
            let mut st = lock(&self.state);
            st.mute = !st.mute;
            st.mute
        };
        let _ = self.mpv.set_property("mute", mute);
    }

    pub fn adjust_volume(&self, delta: f64) {
        let volume = {
            let mut st = lock(&self.state);
            st.volume = (st.volume + delta).clamp(0.0, 130.0);
            st.volume
        };
        let _ = self.mpv.set_property("volume", volume);
    }

    /// 相对跳转（秒）。直播流 seek 可能无效，mpv 会直接忽略。
    pub fn seek_by(&self, seconds: f64) {
        let _ = self
            .mpv
            .command(&["seek", &format!("{seconds:.3}"), "relative"]);
    }

    /// 按媒体总时长百分比跳转（0..1）。
    pub fn seek_to_fraction(&self, fraction: f64) {
        let fraction = fraction.clamp(0.0, 1.0);
        let _ = self
            .mpv
            .command(&["seek", &format!("{fraction:.4}"), "absolute-percent"]);
    }

    pub fn reload(&self) {
        self.reset_state();
        let _ = self.mpv.command(&["loadfile", &self.url]);
        self.mute_wake();
    }

    pub fn switch_url(&mut self, url: String) {
        self.reset_state();
        let _ = self.mpv.command(&["loadfile", &url]);
        self.url = url;
        self.mute_wake();
    }

    fn reset_state(&self) {
        let mut st = lock(&self.state);
        st.ended = false;
        st.error = None;
        st.pause = false;
        st.time_pos = 0.0;
    }

    fn mute_wake(&self) {
        self.wake.notify();
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.wake.notify();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        // 字段随后按声明顺序 drop：render 先释放，mpv 最后终止。
    }
}

pub fn fmt_time(seconds: f64) -> String {
    if !seconds.is_finite() || seconds <= 0.0 {
        return "00:00".into();
    }
    let total = seconds as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}

fn apply_property(state: &Mutex<PlayerState>, name: &str, data: PropertyData) {
    let mut st = lock(state);
    match (name, data) {
        ("pause", PropertyData::Flag(value)) => st.pause = value,
        ("time-pos", PropertyData::Double(value)) => st.time_pos = value,
        ("duration", PropertyData::Double(value)) => st.duration = value,
        ("volume", PropertyData::Double(value)) => st.volume = value,
        ("mute", PropertyData::Flag(value)) => st.mute = value,
        ("paused-for-cache", PropertyData::Flag(value)) => st.buffering = value,
        ("eof-reached", PropertyData::Flag(value)) => st.ended = value,
        _ => {}
    }
}

fn drain_events(mpv: &Mpv, state: &Mutex<PlayerState>) {
    while let Some(event) = mpv.poll_event() {
        match event {
            Event::PropertyChange { name, data, .. } => apply_property(state, &name, data),
            Event::FileLoaded | Event::VideoReconfig => {
                let width = mpv.get_property::<i64>("dwidth").unwrap_or(0) as i32;
                let height = mpv.get_property::<i64>("dheight").unwrap_or(0) as i32;
                // 排查解码路径用：DY_LIVE_DEBUG_MPV=1 时打印一次硬件解码状态。
                if std::env::var_os("DY_LIVE_DEBUG_MPV").is_some() {
                    let hwdec = mpv
                        .get_property::<String>("hwdec-current")
                        .unwrap_or_default();
                    let pixel = mpv
                        .get_property::<String>("video-params/pixelformat")
                        .unwrap_or_default();
                    let vo = mpv.get_property::<String>("vo").unwrap_or_default();
                    eprintln!("dy-live mpv: {width}x{height} vo={vo} hwdec={hwdec} pixel={pixel}");
                }
                let mut st = lock(state);
                st.file_loaded = true;
                st.ended = false;
                if width > 0 && height > 0 {
                    st.width = width;
                    st.height = height;
                }
            }
            Event::EndFile { reason, error, .. } => {
                let mut st = lock(state);
                st.ended = true;
                if matches!(reason, rsmpv::EndFileReason::Error) {
                    st.error = Some(
                        error
                            .map(|err| format!("{err}"))
                            .unwrap_or_else(|| "播放错误".into()),
                    );
                }
            }
            Event::Shutdown => {
                lock(state).ended = true;
                break;
            }
            _ => {}
        }
    }
}

/// 无头自检：连 mpv、等第一帧、写成 PPM（P6），不需要 GPUI 窗口。
///
/// 用法：`dy-live-gui --probe <url|文件> [out.ppm]`
pub fn probe(url: &str, out: &str) -> Result<(), String> {
    let player = Player::new_probe(url.to_string())?;
    let deadline = std::time::Instant::now() + Duration::from_secs(25);
    loop {
        if let Some(image) = player.take_frame() {
            let bytes = image.as_bytes(0).ok_or_else(|| "帧没有数据".to_string())?;
            let size = image.size(0);
            let width = size.width.0 as u32;
            let height = size.height.0 as u32;
            if width == 0 || height == 0 {
                return Err("帧尺寸为 0".into());
            }

            // RenderImage 是 BGRA，PPM 要 RGB。
            let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
            for pixel in bytes.as_chunks::<4>().0 {
                rgb.push(pixel[2]);
                rgb.push(pixel[1]);
                rgb.push(pixel[0]);
            }
            let header = format!("P6\n{width} {height}\n255\n");
            let mut file = Vec::with_capacity(header.len() + rgb.len());
            file.extend_from_slice(header.as_bytes());
            file.extend_from_slice(&rgb);
            std::fs::write(out, file).map_err(|err| format!("写 {out} 失败: {err}"))?;

            let snapshot = player.snapshot();
            println!(
                "probe ok: {width}x{height}, pause={}, {}",
                snapshot.pause,
                player.status_line()
            );
            println!("wrote {out}");
            return Ok(());
        }
        if std::time::Instant::now() > deadline {
            return Err("25 秒内没有收到视频帧".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn render_loop(
    mpv: Arc<Mpv>,
    render: Arc<Mutex<OwnedRenderContext>>,
    sink: Arc<FrameSink>,
    state: Arc<Mutex<PlayerState>>,
    wake: Arc<Wake>,
    stop: Arc<AtomicBool>,
    target: Arc<AtomicU64>,
) {
    let mut buffer: Vec<u8> = Vec::new();
    let debug = std::env::var_os("DY_LIVE_DEBUG_MPV").is_some();
    let mut last_dims = (0, 0);
    while !stop.load(Ordering::Relaxed) {
        wake.wait(Duration::from_millis(50));
        if stop.load(Ordering::Relaxed) {
            break;
        }

        drain_events(&mpv, &state);

        let (source_w, source_h) = {
            let st = lock(&state);
            (st.width, st.height)
        };
        if source_w <= 0 || source_h <= 0 {
            continue;
        }

        // 按 UI 报告的视频显示尺寸降采样，但绝不超过源分辨率。
        let (width, height) = {
            let packed = target.load(Ordering::Relaxed);
            if packed == 0 {
                (source_w, source_h)
            } else {
                let want_w = (packed >> 32) as f32;
                let want_h = (packed & 0xffff_ffff) as f32;
                let scale = (want_w / source_w as f32)
                    .min(want_h / source_h as f32)
                    .min(1.0);
                (
                    ((source_w as f32 * scale).round() as i32).max(2),
                    ((source_h as f32 * scale).round() as i32).max(2),
                )
            }
        };

        let mut ctx = lock(&render);
        if !ctx.update() {
            continue;
        }
        let Ok(info) = ctx.next_frame_info() else {
            continue;
        };
        if !info.present {
            continue;
        }

        if debug && last_dims != (width, height) {
            last_dims = (width, height);
            eprintln!("dy-live render: {width}x{height} <- {source_w}x{source_h}");
        }

        let need = width as usize * height as usize * 4;
        if buffer.len() < need {
            buffer.resize(need, 0);
        }
        let stride = width as usize * 4;
        if ctx
            .render_software(
                width,
                height,
                SwPixelFormat::Bgr0,
                stride,
                &mut buffer[..need],
            )
            .is_err()
        {
            continue;
        }
        // mpv 的 bgr0 第四字节是垃圾值，GPUI 要 BGRA。
        for pixel in buffer[..need].as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }

        let data = std::mem::take(&mut buffer);
        if let Some(reused) = sink.publish(data, width, height) {
            buffer = reused;
        }
        ctx.report_swap();
    }
}
