//! 弹幕的文字 shaping 缓存与绘制。
//!
//! GPUI 没有 stroke 文本，描边通过把同一行文字在四个方向偏移后先画深色、
//! 再画正文实现。ShapedLine 按 (文本, 描边标记, 颜色, 字体, 字号, 生效 alpha) 缓存，动画只改坐标。
//! 字体由调用方显式传入：测量（帧回调，空文本样式）和绘制（canvas，继承主题字体）必须用同一个 Font，
//! 否则两边会解析到不同字体族/字重，正文和描边对不上。

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use danmaku_engine::Visible;
use gpui_kit::*;

/// 弹幕文字的字体 + 字号；measure 与 paint 两侧共用同一份，避免环境文本样式影响塑形。
#[derive(Clone)]
pub struct DanmakuText {
    pub font: Font,
    pub font_size: Pixels,
}

#[derive(Default)]
pub struct DanmakuCache {
    // (文本, 是否描边, 颜色 key, 字体, 字号 bits, 生效 alpha bits)
    lines: HashMap<(String, bool, u32, Font, u32, u32), ShapedLine>,
}

impl DanmakuCache {
    pub fn clear(&mut self) {
        self.lines.clear();
    }

    pub fn line(
        &mut self,
        text: &str,
        is_outline: bool,
        color_key: u32,
        color: Hsla,
        text_style: &DanmakuText,
        window: &mut Window,
    ) -> &ShapedLine {
        let key = (
            text.to_string(),
            is_outline,
            color_key,
            text_style.font.clone(),
            text_style.font_size.as_f32().to_bits(),
            color.a.to_bits(),
        );
        if !self.lines.contains_key(&key) {
            if self.lines.len() > 1_200 {
                self.lines.clear();
            }
            let run = TextRun {
                len: text.len(),
                font: text_style.font.clone(),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window.text_system().shape_line(
                text.to_string().into(),
                text_style.font_size,
                &[run],
                None,
            );
            self.lines.insert(key.clone(), line);
        }
        self.lines.get(&key).expect("just inserted")
    }

    pub fn measure(
        &mut self,
        text: &str,
        color_key: u32,
        color: Hsla,
        text_style: &DanmakuText,
        window: &mut Window,
    ) -> f32 {
        self.line(text, false, color_key, color, text_style, window)
            .width()
            .as_f32()
    }
}

/// 文本里是否可能含 emoji / color-glyph 字形。
///
/// GPUI 对 `ShapedGlyph.is_emoji` 的字形走 `Window::paint_emoji`（PolychromeSprite），
/// opacity 取的是 `element_opacity()`（=1.0），不吃 `ShapedLine` 里的颜色/alpha；
/// 而且应用侧拿不到 `ShapedLine` 内部的 `is_emoji`（`Window::with_element_opacity` 是
/// `pub(crate)`）。对含 emoji 的文本因此只画一遍正文，不做 4 遍偏移描边，
/// 避免 emoji 被以 100% 不透明画 5 份叠成黑块。
fn has_emoji(text: &str) -> bool {
    text.chars().any(|ch| {
        matches!(
            ch as u32,
            0x00A9
                | 0x00AE
                | 0x203C
                | 0x2049
                | 0x2122
                | 0x2139
                | 0x2300..=0x23FF
                | 0x2600..=0x27BF
                | 0x2B00..=0x2BFF
                | 0x3030
                | 0x303D
                | 0x3297
                | 0x3299
                | 0x1F000..=0x1FAFF
                | 0xFE0F
        )
    })
}

const OUTLINE_DIRS: [(f32, f32); 4] = [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)];

/// 在 canvas 里画一帧弹幕。
pub fn paint_items(
    items: &[Visible],
    cache: &Rc<RefCell<DanmakuCache>>,
    bounds: Bounds<Pixels>,
    text_style: &DanmakuText,
    lane_height: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    if items.is_empty() {
        return;
    }
    let mut cache = cache.borrow_mut();
    let outline: Hsla = rgba(0x0000_00E0).into();
    let offset = px(1.2);

    for item in items {
        let x = bounds.origin.x + px(item.x);
        let y = bounds.origin.y + px(item.y);
        let color: Hsla = rgba(item.color).into();
        let color = color.opacity(item.opacity);
        let outline = outline.opacity(item.opacity);

        // 含 emoji 的文本跳过描边：emoji 走 paint_emoji，不吃 alpha，多画几遍就是叠黑块。
        if !has_emoji(&item.text) {
            for (dx, dy) in OUTLINE_DIRS {
                let line = cache.line(&item.text, true, 0, outline, text_style, window);
                let _ = line.paint(
                    point(x + offset * dx, y + offset * dy),
                    lane_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        }

        let line = cache.line(&item.text, false, item.color, color, text_style, window);
        let _ = line.paint(point(x, y), lane_height, TextAlign::Left, None, window, cx);
    }
}
