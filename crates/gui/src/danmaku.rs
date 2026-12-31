//! 弹幕的文字 shaping 缓存与绘制。
//!
//! GPUI 没有 stroke 文本，描边通过把同一行文字在四个方向偏移后先画深色、
//! 再画正文实现。ShapedLine 按 (文本, 描边标记, 颜色, 字号, 生效 alpha) 缓存，动画只改坐标。

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use danmaku_engine::Visible;
use gpui_kit::*;

#[derive(Default)]
pub struct DanmakuCache {
    // (文本, 是否描边, 颜色 key, 字号 bits, 生效 alpha bits)
    lines: HashMap<(String, bool, u32, u32, u32), ShapedLine>,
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
        font_size: Pixels,
        window: &mut Window,
    ) -> &ShapedLine {
        let key = (
            text.to_string(),
            is_outline,
            color_key,
            font_size.as_f32().to_bits(),
            color.a.to_bits(),
        );
        if !self.lines.contains_key(&key) {
            if self.lines.len() > 1_200 {
                self.lines.clear();
            }
            let mut font = window.text_style().font();
            font.weight = FontWeight::SEMIBOLD;
            let run = TextRun {
                len: text.len(),
                font,
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line =
                window
                    .text_system()
                    .shape_line(text.to_string().into(), font_size, &[run], None);
            self.lines.insert(key.clone(), line);
        }
        self.lines.get(&key).expect("just inserted")
    }

    pub fn measure(
        &mut self,
        text: &str,
        color_key: u32,
        color: Hsla,
        font_size: Pixels,
        window: &mut Window,
    ) -> f32 {
        self.line(text, false, color_key, color, font_size, window)
            .width()
            .as_f32()
    }
}

/// 在 canvas 里画一帧弹幕。
pub fn paint_items(
    items: &[Visible],
    cache: &Rc<RefCell<DanmakuCache>>,
    bounds: Bounds<Pixels>,
    font_size: Pixels,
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

        for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)] {
            let line = cache.line(&item.text, true, 0, outline, font_size, window);
            let _ = line.paint(
                point(x + offset * dx, y + offset * dy),
                lane_height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }

        let line = cache.line(&item.text, false, item.color, color, font_size, window);
        let _ = line.paint(point(x, y), lane_height, TextAlign::Left, None, window, cx);
    }
}
