pub const DEFAULT_LANES: usize = 5;
pub const DEFAULT_DURATION_MS: i64 = 9_000;
pub const LANE_CLEAR_PROGRESS: f64 = 0.35;

#[derive(Debug, Clone, PartialEq)]
pub struct DanmakuItem {
    pub id: u64,
    pub text: String,
    pub from_partner: bool,
    pub lane: usize,
    pub started_ms: i64,
}

#[derive(Debug, Clone)]
pub struct DanmakuBoard {
    lanes: usize,
    duration_ms: i64,
    items: Vec<DanmakuItem>,
    next_id: u64,
    suppressed: bool,
    unread: u32,
}

impl Default for DanmakuBoard {
    fn default() -> Self {
        Self::new(DEFAULT_LANES, DEFAULT_DURATION_MS)
    }
}

impl DanmakuBoard {
    pub fn new(lanes: usize, duration_ms: i64) -> Self {
        Self {
            lanes: lanes.max(1),
            duration_ms: duration_ms.max(1_000),
            items: Vec::new(),
            next_id: 1,
            suppressed: false,
            unread: 0,
        }
    }

    pub fn set_suppressed(&mut self, suppressed: bool) {
        self.suppressed = suppressed;
    }

    pub fn suppressed(&self) -> bool {
        self.suppressed
    }

    pub fn unread(&self) -> u32 {
        self.unread
    }

    pub fn mark_read(&mut self) {
        self.unread = 0;
    }

    pub fn push(&mut self, text: &str, from_partner: bool, now_ms: i64) -> Option<u64> {
        if self.suppressed {
            if from_partner {
                self.unread += 1;
            }
            return None;
        }
        self.prune(now_ms);
        let lane = self.pick_lane(now_ms);
        let id = self.next_id;
        self.next_id += 1;
        self.items.push(DanmakuItem {
            id,
            text: text.to_string(),
            from_partner,
            lane,
            started_ms: now_ms,
        });
        Some(id)
    }

    fn pick_lane(&self, now_ms: i64) -> usize {
        let mut best_lane = 0usize;
        let mut best_progress = -1.0f64;
        for lane in 0..self.lanes {
            let last_progress = self
                .items
                .iter()
                .filter(|item| item.lane == lane)
                .map(|item| self.progress(item, now_ms))
                .fold(1.0f64, f64::min);
            if last_progress >= LANE_CLEAR_PROGRESS {
                return lane;
            }
            if last_progress > best_progress {
                best_progress = last_progress;
                best_lane = lane;
            }
        }
        best_lane
    }

    pub fn progress(&self, item: &DanmakuItem, now_ms: i64) -> f64 {
        ((now_ms - item.started_ms) as f64 / self.duration_ms as f64).clamp(0.0, 1.0)
    }

    pub fn translate_x_percent(&self, item: &DanmakuItem, now_ms: i64) -> f64 {
        105.0 - self.progress(item, now_ms) * 240.0
    }

    fn prune(&mut self, now_ms: i64) {
        let duration = self.duration_ms;
        self.items
            .retain(|item| now_ms - item.started_ms < duration);
    }

    pub fn active(&mut self, now_ms: i64) -> Vec<DanmakuItem> {
        self.prune(now_ms);
        self.items.clone()
    }

    pub fn active_count(&mut self, now_ms: i64) -> usize {
        self.prune(now_ms);
        self.items.len()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_spread_across_lanes() {
        let mut board = DanmakuBoard::new(3, 9_000);
        board.push("one", true, 0);
        board.push("two", true, 100);
        board.push("three", true, 200);
        let items = board.active(200);
        let lanes: Vec<usize> = items.iter().map(|item| item.lane).collect();
        assert_eq!(lanes, vec![0, 1, 2]);
    }

    #[test]
    fn lane_reused_after_clear_progress() {
        let mut board = DanmakuBoard::new(1, 10_000);
        board.push("one", true, 0);
        board.push("two", true, 4_000);
        let items = board.active(4_000);
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|item| item.lane == 0));
    }

    #[test]
    fn suppressed_messages_count_unread_without_showing() {
        let mut board = DanmakuBoard::default();
        board.set_suppressed(true);
        assert_eq!(board.push("hello", true, 0), None);
        assert_eq!(board.push("again", true, 100), None);
        assert_eq!(board.push("mine", false, 200), None);
        assert_eq!(board.unread(), 2);
        assert_eq!(board.active_count(200), 0);
        board.mark_read();
        assert_eq!(board.unread(), 0);
        board.set_suppressed(false);
        assert!(board.push("shown", true, 300).is_some());
        assert_eq!(board.active_count(300), 1);
    }

    #[test]
    fn items_expire_after_duration() {
        let mut board = DanmakuBoard::new(2, 5_000);
        board.push("one", true, 0);
        assert_eq!(board.active_count(4_999), 1);
        assert_eq!(board.active_count(5_000), 0);
    }

    #[test]
    fn progress_and_translation_move_left() {
        let mut board = DanmakuBoard::new(1, 10_000);
        board.push("one", true, 0);
        let item = board.active(0)[0].clone();
        assert_eq!(board.progress(&item, 0), 0.0);
        assert_eq!(board.progress(&item, 5_000), 0.5);
        assert!(board.translate_x_percent(&item, 5_000) < board.translate_x_percent(&item, 0));
    }
}
