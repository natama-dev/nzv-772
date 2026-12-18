pub fn format_duration_ms(ms: i64) -> String {
    let total_secs = (ms.max(0)) / 1000;
    let hours = total_secs / 3600;
    let minutes = (total_secs % 3600) / 60;
    let seconds = total_secs % 60;
    if hours > 0 {
        format!("{}:{:02}:{:02}", hours, minutes, seconds)
    } else {
        format!("{}:{:02}", minutes, seconds)
    }
}

pub fn format_progress(position_ms: i64, duration_ms: Option<i64>) -> String {
    match duration_ms {
        Some(duration) if duration > 0 => format!(
            "{} / {}",
            format_duration_ms(position_ms),
            format_duration_ms(duration)
        ),
        _ => format_duration_ms(position_ms),
    }
}

pub fn format_countdown_secs(secs: i64) -> String {
    format_duration_ms(secs.max(0) * 1000)
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} B", bytes)
    } else {
        format!("{:.1} {}", value, UNITS[unit])
    }
}

pub fn format_rate(rate_milli: u32) -> String {
    if rate_milli % 1000 == 0 {
        format!("{}x", rate_milli / 1000)
    } else {
        let text = format!("{:.2}", rate_milli as f64 / 1000.0);
        format!("{}x", text.trim_end_matches('0').trim_end_matches('.'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_format_like_preview() {
        assert_eq!(format_duration_ms(0), "0:00");
        assert_eq!(format_duration_ms(21_000), "0:21");
        assert_eq!(format_duration_ms(1_930_000), "32:10");
        assert_eq!(format_duration_ms(4_600_000), "1:16:40");
        assert_eq!(format_duration_ms(-5), "0:00");
    }

    #[test]
    fn progress_pairs_position_and_duration() {
        assert_eq!(format_progress(21_000, Some(199_000)), "0:21 / 3:19");
        assert_eq!(format_progress(21_000, None), "0:21");
        assert_eq!(format_progress(21_000, Some(0)), "0:21");
    }

    #[test]
    fn countdown_and_bytes() {
        assert_eq!(format_countdown_secs(3600), "1:00:00");
        assert_eq!(format_countdown_secs(59), "0:59");
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
    }

    #[test]
    fn rates_trim_trailing_zeros() {
        assert_eq!(format_rate(1000), "1x");
        assert_eq!(format_rate(1250), "1.25x");
        assert_eq!(format_rate(500), "0.5x");
        assert_eq!(format_rate(2000), "2x");
    }
}
