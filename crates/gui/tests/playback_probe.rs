//! 无头播放链路测试：不需要窗口、不需要声卡，CI 里也能跑。
//!
//! 直接调用二进制的 `--probe` 模式：libmpv 解码本地视频 → 软件渲染 →
//! 写出 PPM。这里校验帧尺寸、像素非空、颜色不是单一色。

use std::path::PathBuf;
use std::process::Command;

fn have_ffmpeg() -> bool {
    Command::new("sh")
        .args(["-c", "command -v ffmpeg >/dev/null 2>&1"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn test_video() -> Option<PathBuf> {
    let path = std::env::temp_dir().join("dy-live-probe-test.mp4");
    if path.exists() {
        return Some(path);
    }
    if !have_ffmpeg() {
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
            "3",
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

fn parse_ppm(bytes: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    if !bytes.starts_with(b"P6") {
        return None;
    }
    let mut idx = 0usize;
    let token = |idx: &mut usize| -> Option<String> {
        while *idx < bytes.len() && bytes[*idx].is_ascii_whitespace() {
            *idx += 1;
        }
        let start = *idx;
        while *idx < bytes.len() && !bytes[*idx].is_ascii_whitespace() {
            *idx += 1;
        }
        (start != *idx).then(|| String::from_utf8_lossy(&bytes[start..*idx]).into_owned())
    };
    let _ = token(&mut idx)?;
    let w: usize = token(&mut idx)?.parse().ok()?;
    let h: usize = token(&mut idx)?.parse().ok()?;
    let _max: usize = token(&mut idx)?.parse().ok()?;
    idx += 1;
    let need = w * h * 3;
    Some((w, h, bytes.get(idx..idx + need)?.to_vec()))
}

#[test]
fn probe_renders_a_real_video_frame() {
    let Some(video) = test_video() else {
        eprintln!("跳过：没有 ffmpeg，无法生成测试视频");
        return;
    };
    let out = std::env::temp_dir().join("dy-live-probe-test.ppm");
    let output = Command::new(env!("CARGO_BIN_EXE_dy-live-gui"))
        .args(["--probe", &video.to_string_lossy(), &out.to_string_lossy()])
        .output()
        .expect("启动 dy-live-gui --probe 失败");
    assert!(
        output.status.success(),
        "probe 失败（{:?}）\nstdout:\n{}\nstderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );

    let bytes = std::fs::read(&out).expect("probe 没有写出 PPM");
    let (w, h, rgb) = parse_ppm(&bytes).expect("PPM 解析失败");
    assert_eq!((w, h), (640, 360), "帧尺寸不对");

    let distinct: std::collections::HashSet<u32> = rgb
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| ((p[0] as u32) << 16) | ((p[1] as u32) << 8) | p[2] as u32)
        .collect();
    assert!(distinct.len() > 32, "帧颜色太少：{}", distinct.len());

    let colorful = rgb
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|p| p.iter().max().unwrap() - p.iter().min().unwrap() > 40)
        .count() as f64
        / (rgb.len() / 3) as f64;
    assert!(colorful > 0.05, "彩色像素太少：{colorful:.3}");

    let _ = std::fs::remove_file(&out);
}
