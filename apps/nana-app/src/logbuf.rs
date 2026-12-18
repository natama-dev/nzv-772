use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_LINES: usize = 500;

static LINES: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

pub fn log_line(message: &str) {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0);
    if let Ok(mut lines) = LINES.lock() {
        lines.push_back(format!("[{}] {}", now_ms, message));
        while lines.len() > MAX_LINES {
            lines.pop_front();
        }
    }
}

pub fn lines() -> Vec<String> {
    LINES
        .lock()
        .map(|lines| lines.iter().cloned().collect())
        .unwrap_or_default()
}

pub fn clear() {
    if let Ok(mut lines) = LINES.lock() {
        lines.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_buffer_keeps_lines() {
        clear();
        log_line("boot");
        log_line("ready");
        let all = lines();
        assert_eq!(all.len(), 2);
        assert!(all[0].contains("boot"));
        clear();
        assert!(lines().is_empty());
    }
}
