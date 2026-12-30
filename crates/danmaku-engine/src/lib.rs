//! 弹幕轨道引擎：纯逻辑，无 UI、无字体依赖。
//!
//! 输入是已测好宽度的弹幕，输出每一帧应该画在哪里。
//! 时钟由调用方提供（跟播放器暂停冻结），引擎本身不读系统时间。

use std::collections::{HashSet, VecDeque};

/// 弹幕模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// 从右向左滚动。
    Scroll,
    /// 顶部固定。
    Top,
    /// 底部固定。
    Bottom,
}

/// 待入轨的一条弹幕。
#[derive(Clone, Debug)]
pub struct Item {
    /// 协议里的消息 id，用于去重。
    pub id: String,
    pub text: String,
    /// `0xRRGGBBAA`
    pub color: u32,
    pub mode: Mode,
    /// 由 UI 测量或估算的像素宽度（字号已计入）。
    pub width_px: f32,
}

/// 当前应该绘制的一条弹幕。
#[derive(Clone, Debug, PartialEq)]
pub struct Visible {
    pub text: String,
    pub color: u32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub mode: Mode,
    /// 0..=1，已乘上配置里的全局透明度。
    pub opacity: f32,
}

/// 弹幕设置。默认值参考 DTV / 常见直播客户端。
#[derive(Clone, Debug)]
pub struct Config {
    pub font_size: f32,
    /// 0.2..=1
    pub opacity: f32,
    /// 显示区域占比：0.25 / 0.5 / 0.75 / 1.0
    pub area_ratio: f32,
    /// 滚动弹幕从右到左的总时长（毫秒）。
    pub duration_ms: u64,
    /// 轨道高度 = round(font_size * factor)。
    pub lane_height_factor: f32,
    /// 弹幕区上下留白。
    pub vertical_padding: f32,
    /// 前后弹幕之间至少留出的水平间距。
    pub gap_px: f32,
    /// 排不进轨道时最多等待多久，超时丢弃。
    pub max_wait_ms: u64,
    /// 每秒最多放行多少条（低配模式会调小）。
    pub max_per_sec: usize,
    /// 轨道数量上限（0 = 不限制）。
    pub max_lanes: usize,
    /// 去重窗口大小。
    pub dedup_capacity: usize,
}

impl Default for Config {
    fn default() -> Self {
        // 对齐 B 站网页端的默认弹幕设置：字号「中」25px、滚动速度「正常」
        // 8s、显示区域 50%（上半屏）。唯一不同的是不透明度取 50%——B 站默认
        // 100% 会糊住画面，这里默认让弹幕更淡一点（用户可在设置里改）。
        Self {
            font_size: 25.0,
            opacity: 0.5,
            area_ratio: 0.5,
            duration_ms: 8_000,
            lane_height_factor: 1.5,
            vertical_padding: 8.0,
            gap_px: 18.0,
            max_wait_ms: 1_600,
            max_per_sec: 60,
            max_lanes: 0,
            dedup_capacity: 400,
        }
    }
}

impl Config {
    /// 低配模式：限制轨道与放行速度。
    pub fn low_perf() -> Self {
        Self {
            max_lanes: 12,
            max_per_sec: 24,
            ..Self::default()
        }
    }

    pub fn lane_height(&self) -> f32 {
        (self.font_size * self.lane_height_factor).round().max(1.0)
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct LastItem {
    start: f64,
    duration: f64,
    width: f32,
    speed: f32,
}

#[derive(Clone, Copy, Debug, Default)]
struct ScrollLane {
    last: Option<LastItem>,
}

#[derive(Clone, Debug)]
struct Active {
    text: String,
    color: u32,
    mode: Mode,
    lane: usize,
    start: f64,
    duration: f64,
    width: f32,
    speed: f32,
}

#[derive(Clone, Debug)]
struct Queued {
    item: Item,
    width: f32,
    queued_at: f64,
}

struct Seen {
    capacity: usize,
    order: VecDeque<String>,
    set: HashSet<String>,
}

impl Seen {
    fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            order: VecDeque::new(),
            set: HashSet::new(),
        }
    }

    fn insert(&mut self, id: &str) -> bool {
        if !self.set.insert(id.to_string()) {
            return false;
        }
        self.order.push_back(id.to_string());
        while self.order.len() > self.capacity {
            if let Some(old) = self.order.pop_front() {
                self.set.remove(&old);
            }
        }
        true
    }
}

pub struct Engine {
    config: Config,
    viewport_w: f32,
    viewport_h: f32,
    lane_height: f32,
    lanes: Vec<ScrollLane>,
    fixed_top: Vec<f64>,
    fixed_bottom: Vec<f64>,
    items: Vec<Active>,
    queue: VecDeque<Queued>,
    recent: VecDeque<f64>,
    seen: Seen,
    now: f64,
}

impl Engine {
    pub fn new(config: Config) -> Self {
        let mut engine = Self {
            lane_height: config.lane_height(),
            config,
            viewport_w: 1280.0,
            viewport_h: 720.0,
            lanes: Vec::new(),
            fixed_top: Vec::new(),
            fixed_bottom: Vec::new(),
            items: Vec::new(),
            queue: VecDeque::new(),
            recent: VecDeque::new(),
            seen: Seen::new(400),
            now: 0.0,
        };
        engine.seen.capacity = engine.config.dedup_capacity.max(1);
        engine.resize_lanes();
        engine
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// 更新设置；已有弹幕保留，轨道按新设置重算。
    pub fn set_config(&mut self, config: Config) {
        self.config = config;
        self.resize_lanes();
    }

    pub fn now(&self) -> f64 {
        self.now
    }

    pub fn queue_len(&self) -> usize {
        self.queue.len()
    }

    pub fn active_len(&self) -> usize {
        self.items.len()
    }

    pub fn lane_count(&self) -> usize {
        self.lanes.len()
    }

    /// 清空所有在屏 / 排队 / 去重记录，轨道保留。
    ///
    /// 切换直播间、重连弹幕后调用；`now` 之后的时钟照常推进。
    pub fn clear(&mut self) {
        self.items.clear();
        self.queue.clear();
        self.recent.clear();
        self.seen = Seen::new(self.config.dedup_capacity.max(1));
        for lane in &mut self.lanes {
            lane.last = None;
        }
        self.fixed_top
            .iter_mut()
            .for_each(|t| *t = f64::NEG_INFINITY);
        self.fixed_bottom
            .iter_mut()
            .for_each(|t| *t = f64::NEG_INFINITY);
    }

    /// 当前是否没有任何在屏弹幕（UI 用来省掉一次重绘）。
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 更新画面尺寸（窗口缩放时调用）。
    pub fn set_viewport(&mut self, width: f32, height: f32) {
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        if (width - self.viewport_w).abs() < 0.5 && (height - self.viewport_h).abs() < 0.5 {
            return;
        }
        self.viewport_w = width;
        self.viewport_h = height;
        self.resize_lanes();
    }

    fn resize_lanes(&mut self) {
        self.lane_height = self.config.lane_height();
        let usable = (self.viewport_h * self.config.area_ratio).max(self.lane_height);
        let mut count = (usable / self.lane_height).floor() as usize;
        count = count.max(1);
        if self.config.max_lanes > 0 {
            count = count.min(self.config.max_lanes);
        }
        self.lanes.resize_with(count, ScrollLane::default);
        self.fixed_top.resize(count, f64::NEG_INFINITY);
        self.fixed_bottom.resize(count, f64::NEG_INFINITY);
        // 轨道数变少时把旧 item 的轨道夹到范围内。
        let max_lane = count.saturating_sub(1);
        for item in &mut self.items {
            item.lane = item.lane.min(max_lane);
        }
    }

    /// 推入一条弹幕。排不进轨道会先排队，超过 `max_wait_ms` 丢弃。
    pub fn push(&mut self, item: Item, now: f64) {
        if !self.seen.insert(&item.id) {
            return;
        }

        self.recent.retain(|t| now - *t <= 1000.0);
        if self.config.max_per_sec > 0 && self.recent.len() >= self.config.max_per_sec {
            return;
        }
        self.recent.push_back(now);

        let queued = Queued {
            width: item.width_px.max(1.0),
            item,
            queued_at: now,
        };
        if !self.place(queued.clone(), now) {
            self.queue.push_back(queued);
        }
    }

    /// 推进时钟。调用方在暂停时不要推进，弹幕就会冻结。
    pub fn advance(&mut self, now: f64) {
        if now < self.now {
            return;
        }
        self.now = now;

        self.items.retain(|item| item.start + item.duration > now);

        let mut index = 0;
        while index < self.queue.len() {
            if now - self.queue[index].queued_at > self.config.max_wait_ms as f64 {
                self.queue.remove(index);
                continue;
            }
            let queued = self.queue[index].clone();
            if self.place(queued, now) {
                self.queue.remove(index);
            } else {
                index += 1;
            }
        }
    }

    /// 当前所有还活着的弹幕（含刚出发、尚未完全进场的）。
    pub fn visible(&self) -> Vec<Visible> {
        let lane_h = self.lane_height;
        self.items
            .iter()
            .map(|item| {
                let lane = item.lane;
                let (x, y) = match item.mode {
                    Mode::Scroll => (
                        self.viewport_w - item.speed * (self.now - item.start) as f32,
                        self.config.vertical_padding + lane as f32 * lane_h,
                    ),
                    Mode::Top => (
                        (self.viewport_w - item.width) * 0.5,
                        self.config.vertical_padding + lane as f32 * lane_h,
                    ),
                    Mode::Bottom => (
                        (self.viewport_w - item.width) * 0.5,
                        self.config.area_ratio * self.viewport_h
                            - (lane as f32 + 1.0) * lane_h
                            - self.config.vertical_padding,
                    ),
                };
                Visible {
                    text: item.text.clone(),
                    color: item.color,
                    x,
                    y,
                    width: item.width,
                    mode: item.mode,
                    opacity: self.config.opacity,
                }
            })
            .collect()
    }

    fn place(&mut self, queued: Queued, now: f64) -> bool {
        let width = queued.width;
        let duration = self.config.duration_ms as f64;
        match queued.item.mode {
            Mode::Scroll => {
                let speed = (self.viewport_w + width) / duration as f32;
                for (index, lane) in self.lanes.iter().enumerate() {
                    if self.lane_free(*lane, now, speed) {
                        self.lanes[index].last = Some(LastItem {
                            start: now,
                            duration,
                            width,
                            speed,
                        });
                        self.items.push(Active {
                            text: queued.item.text,
                            color: queued.item.color,
                            mode: Mode::Scroll,
                            lane: index,
                            start: now,
                            duration,
                            width,
                            speed,
                        });
                        return true;
                    }
                }
                false
            }
            Mode::Top => {
                for index in 0..self.fixed_top.len() {
                    if self.fixed_top[index] <= now {
                        self.fixed_top[index] = now + duration;
                        self.items.push(Active {
                            text: queued.item.text,
                            color: queued.item.color,
                            mode: Mode::Top,
                            lane: index,
                            start: now,
                            duration,
                            width,
                            speed: 0.0,
                        });
                        return true;
                    }
                }
                false
            }
            Mode::Bottom => {
                for index in 0..self.fixed_bottom.len() {
                    if self.fixed_bottom[index] <= now {
                        self.fixed_bottom[index] = now + duration;
                        self.items.push(Active {
                            text: queued.item.text,
                            color: queued.item.color,
                            mode: Mode::Bottom,
                            lane: index,
                            start: now,
                            duration,
                            width,
                            speed: 0.0,
                        });
                        return true;
                    }
                }
                false
            }
        }
    }

    fn lane_free(&self, lane: ScrollLane, now: f64, speed: f32) -> bool {
        let Some(last) = lane.last else {
            return true;
        };
        let elapsed = now - last.start;
        if elapsed >= last.duration {
            return true;
        }

        // 上一条现在的右边缘。
        let last_left = self.viewport_w - last.speed * elapsed as f32;
        let last_right = last_left + last.width;
        let gap = self.viewport_w - last_right;
        if gap < self.config.gap_px {
            return false;
        }

        if speed <= last.speed {
            return true;
        }

        // 新弹幕更快：算追上所需时间，必须晚于上一条完全离场。
        let catch_up_ms = gap as f64 / (speed - last.speed) as f64;
        let remaining_ms = last.duration - elapsed;
        catch_up_ms > remaining_ms
    }
}

/// 没测字宽时的估算：CJK 按 1em，其他按 0.55em，末尾留一点边距。
pub fn estimate_width(text: &str, font_size: f32) -> f32 {
    let mut em = 0.0f32;
    for ch in text.chars() {
        em += if is_wide(ch) { 1.0 } else { 0.55 };
    }
    (em * font_size + font_size * 0.6).max(8.0)
}

fn is_wide(ch: char) -> bool {
    matches!(ch as u32,
        0x1100..=0x115F
        | 0x2E80..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1FAFF
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, mode: Mode) -> Item {
        Item {
            id: id.into(),
            text: id.into(),
            color: 0xFFFF_FFFF,
            mode,
            width_px: 120.0,
        }
    }

    fn engine() -> Engine {
        let mut engine = Engine::new(Config {
            font_size: 20.0,
            duration_ms: 10_000,
            gap_px: 18.0,
            max_per_sec: 0,
            ..Config::default()
        });
        engine.set_viewport(1000.0, 500.0);
        engine
    }

    #[test]
    fn lanes_follow_area_and_font_size() {
        let engine = engine();
        // 500 * 0.5 / (20*1.5=30) = 8
        assert_eq!(engine.lane_count(), 8);
    }

    #[test]
    fn first_items_fill_lanes_then_queue() {
        let mut engine = engine();
        for index in 0..engine.lane_count() {
            engine.push(item(&format!("a{index}"), Mode::Scroll), 0.0);
        }
        assert_eq!(engine.active_len(), engine.lane_count());
        assert_eq!(engine.queue_len(), 0);

        engine.push(item("overflow", Mode::Scroll), 0.0);
        assert_eq!(engine.active_len(), engine.lane_count());
        assert_eq!(engine.queue_len(), 1);
    }

    #[test]
    fn gap_between_items_in_same_lane() {
        let mut engine = engine();
        engine.set_viewport(1000.0, 30.0); // 1 lane
        assert_eq!(engine.lane_count(), 1);
        engine.push(item("first", Mode::Scroll), 0.0);
        assert_eq!(engine.active_len(), 1);

        // 刚出发时上一条还没完全进场，不允许追尾。
        engine.push(item("second", Mode::Scroll), 0.0);
        assert_eq!(engine.queue_len(), 1);

        // 等上一条完全进场并留出间距后再试。
        engine.advance(1_500.0);
        assert_eq!(engine.active_len(), 2);
        assert_eq!(engine.queue_len(), 0);
    }

    #[test]
    fn faster_item_waits_until_slower_one_leaves() {
        let mut engine = Engine::new(Config {
            duration_ms: 10_000,
            gap_px: 18.0,
            max_per_sec: 0,
            ..Config::default()
        });
        engine.set_viewport(1000.0, 30.0);
        engine.push(item("slow", Mode::Scroll), 0.0);

        // 更宽 -> 更快；在第一条离场前会追上，所以必须排队。
        let mut fast = item("fast", Mode::Scroll);
        fast.width_px = 900.0;
        engine.push(fast, 2_000.0);
        assert_eq!(engine.queue_len(), 1);
    }

    #[test]
    fn fixed_lanes_occupy_until_expiry() {
        let mut engine = Engine::new(Config {
            font_size: 20.0,
            area_ratio: 1.0,
            duration_ms: 10_000,
            max_per_sec: 0,
            ..Config::default()
        });
        engine.set_viewport(1000.0, 90.0); // 3 lanes
        engine.push(item("top1", Mode::Top), 0.0);
        engine.push(item("top2", Mode::Top), 10.0);
        engine.push(item("top3", Mode::Top), 20.0);
        assert_eq!(engine.active_len(), 3);

        engine.push(item("top4", Mode::Top), 30.0);
        assert_eq!(engine.queue_len(), 1);
    }

    #[test]
    fn queue_drops_after_max_wait() {
        let mut engine = engine();
        engine.set_viewport(1000.0, 30.0);
        engine.push(item("first", Mode::Scroll), 0.0);
        engine.push(item("late", Mode::Scroll), 0.0);
        assert_eq!(engine.queue_len(), 1);

        engine.advance(1_700.0);
        assert_eq!(engine.queue_len(), 0);
        assert_eq!(engine.active_len(), 1);
    }

    #[test]
    fn expired_items_disappear() {
        let mut engine = engine();
        engine.push(item("a", Mode::Top), 0.0);
        engine.advance(5_000.0);
        assert_eq!(engine.active_len(), 1);
        engine.advance(10_001.0);
        assert_eq!(engine.active_len(), 0);
    }

    #[test]
    fn dedup_uses_id() {
        let mut engine = engine();
        engine.push(item("same", Mode::Scroll), 0.0);
        engine.push(item("same", Mode::Scroll), 1.0);
        assert_eq!(engine.active_len(), 1);
        assert_eq!(engine.queue_len(), 0);
    }

    #[test]
    fn rate_limit_drops_excess() {
        let mut engine = Engine::new(Config {
            max_per_sec: 2,
            ..Config::default()
        });
        engine.set_viewport(1000.0, 500.0);
        engine.push(item("1", Mode::Scroll), 0.0);
        engine.push(item("2", Mode::Scroll), 0.0);
        engine.push(item("3", Mode::Scroll), 0.0);
        assert_eq!(engine.active_len(), 2);

        // 一秒后重新放行。
        engine.push(item("4", Mode::Scroll), 1_100.0);
        assert_eq!(engine.active_len(), 3);
    }

    #[test]
    fn visible_x_moves_left() {
        let mut engine = engine();
        engine.set_viewport(1000.0, 30.0);
        engine.push(item("a", Mode::Scroll), 0.0);
        engine.advance(5_000.0);
        let visible = engine.visible();
        assert_eq!(visible.len(), 1);
        assert!(visible[0].x < 1000.0);
    }

    #[test]
    fn clear_drops_items_and_lanes() {
        let mut engine = engine();
        engine.set_viewport(1000.0, 30.0);
        engine.push(item("a", Mode::Scroll), 0.0);
        engine.push(item("b", Mode::Scroll), 0.0);
        assert_eq!(engine.active_len(), 1);
        assert_eq!(engine.queue_len(), 1);

        engine.clear();
        assert!(engine.is_empty());
        assert_eq!(engine.queue_len(), 0);

        // 同一 id 清空后可以重新进场，轨道也能立即复用。
        engine.push(item("a", Mode::Scroll), 0.0);
        assert_eq!(engine.active_len(), 1);
    }

    #[test]
    fn width_estimate_counts_cjk() {
        let cjk = estimate_width("中文", 20.0);
        let ascii = estimate_width("ab", 20.0);
        assert!(cjk > ascii);
    }
}
