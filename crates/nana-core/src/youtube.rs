use serde::{Deserialize, Serialize};

pub const YOUTUBE_VIDEO_ID_LEN: usize = 11;
pub const MAX_YOUTUBE_QUERY_BYTES: usize = 256;
pub const MAX_YOUTUBE_INPUT_BYTES: usize = 2_048;
pub const MAX_YOUTUBE_PAGE_TOKEN_BYTES: usize = 512;
pub const MAX_YOUTUBE_CHANNEL_BYTES: usize = 256;
pub const MAX_YOUTUBE_THUMBNAIL_BYTES: usize = 1_024;
pub const YOUTUBE_SEARCH_MAX_RESULTS: u32 = 25;
pub const YOUTUBE_SEARCH_DAILY_LIMIT: u32 = 100;
pub const YOUTUBE_UNITS_DAILY_LIMIT: u32 = 10_000;
pub const YOUTUBE_SEARCH_CACHE_TTL_SECS: i64 = 3_600;
pub const YOUTUBE_VIDEO_CACHE_TTL_SECS: i64 = 86_400;
pub const YOUTUBE_NOT_FOUND_CACHE_TTL_SECS: i64 = 3_600;
pub const YOUTUBE_DEFAULT_BASE_URL: &str = "https://www.googleapis.com/youtube/v3";
pub const OUT_OF_LUCK_MESSAGE: &str = "You're out of luck";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct YoutubeVideo {
    pub video_id: String,
    pub title: String,
    pub channel_title: String,
    pub duration_ms: Option<i64>,
    pub is_live: bool,
    pub thumbnail_url: String,
    pub embeddable: bool,
    pub region_blocked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct YoutubeSearchRequest {
    pub query: String,
    pub page_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct YoutubeSearchResponse {
    pub items: Vec<YoutubeVideo>,
    pub next_page_token: Option<String>,
    pub stale: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct YoutubeResolveRequest {
    pub url_or_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct YoutubeResolveResponse {
    pub video: YoutubeVideo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct YoutubeStatusResponse {
    pub configured: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct YoutubeErrorBody {
    pub error: String,
}

pub fn youtube_error_body(code: &str) -> String {
    let safe = matches!(code, "quota" | "upstream" | "not_configured" | "not_found");
    if safe {
        format!("{{\"error\":\"{}\"}}", code)
    } else {
        "{\"error\":\"upstream\"}".to_string()
    }
}

pub fn valid_youtube_video_id(video_id: &str) -> bool {
    video_id.len() == YOUTUBE_VIDEO_ID_LEN
        && video_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn parse_youtube_video_id(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_YOUTUBE_INPUT_BYTES {
        return None;
    }
    if valid_youtube_video_id(trimmed) {
        return Some(trimmed.to_string());
    }
    let without_scheme = match trimmed.split_once("://") {
        Some((scheme, rest)) => {
            if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
                rest
            } else {
                return None;
            }
        }
        None => trimmed,
    };
    let (authority, path_and_query) = match without_scheme.find('/') {
        Some(index) => (
            &without_scheme[..index],
            &without_scheme[index..],
        ),
        None => (without_scheme, ""),
    };
    let host = authority
        .rsplit('@')
        .next()
        .unwrap_or(authority)
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let (path, query) = match path_and_query.split_once('?') {
        Some((path, query)) => (path, query),
        None => (path_and_query, ""),
    };
    let path = path.split('#').next().unwrap_or(path);
    let query = query.split('#').next().unwrap_or(query);
    if host == "youtu.be" || host == "www.youtu.be" {
        let segment = path.trim_start_matches('/').split('/').next().unwrap_or("");
        if valid_youtube_video_id(segment) {
            return Some(segment.to_string());
        }
        return None;
    }
    let known_host = matches!(
        host.as_str(),
        "youtube.com"
            | "www.youtube.com"
            | "m.youtube.com"
            | "music.youtube.com"
            | "youtube-nocookie.com"
            | "www.youtube-nocookie.com"
    );
    if !known_host {
        return None;
    }
    let segments: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    match segments.as_slice() {
        ["watch"] => {
            for pair in query.split('&') {
                if let Some((name, value)) = pair.split_once('=') {
                    if name == "v" && valid_youtube_video_id(value) {
                        return Some(value.to_string());
                    }
                }
            }
            None
        }
        ["shorts", id] | ["live", id] | ["embed", id] | ["v", id] => {
            if valid_youtube_video_id(id) {
                Some((*id).to_string())
            } else {
                None
            }
        }
        _ => None,
    }
}

pub fn normalize_search_query(raw: &str) -> Option<String> {
    if raw.len() > MAX_YOUTUBE_QUERY_BYTES * 4 {
        return None;
    }
    let mut normalized = String::new();
    for word in raw.split_whitespace() {
        if !normalized.is_empty() {
            normalized.push(' ');
        }
        normalized.push_str(&word.to_lowercase());
    }
    if normalized.is_empty() || normalized.len() > MAX_YOUTUBE_QUERY_BYTES {
        return None;
    }
    Some(normalized)
}

pub fn parse_iso8601_duration_ms(raw: &str) -> Option<i64> {
    let rest = raw.strip_prefix('P')?;
    let (date_part, time_part) = match rest.split_once('T') {
        Some((date, time)) => (date, Some(time)),
        None => (rest, None),
    };
    let mut total_ms: i64 = 0;
    if !date_part.is_empty() {
        let days = date_part.strip_suffix('D')?;
        total_ms = total_ms.checked_add(parse_duration_number(days)?.checked_mul(86_400_000)?)?;
    }
    if let Some(time) = time_part {
        if time.is_empty() {
            return None;
        }
        let mut remaining = time;
        let mut seen_any = false;
        for (suffix, multiplier) in [('H', 3_600_000i64), ('M', 60_000i64), ('S', 1_000i64)] {
            if let Some(index) = remaining.find(suffix) {
                let (number, after) = remaining.split_at(index);
                total_ms = total_ms
                    .checked_add(parse_duration_number(number)?.checked_mul(multiplier)?)?;
                remaining = &after[suffix.len_utf8()..];
                seen_any = true;
            }
        }
        if !remaining.is_empty() || !seen_any {
            return None;
        }
    } else if date_part.is_empty() {
        return None;
    }
    if total_ms < 0 {
        return None;
    }
    Some(total_ms)
}

fn parse_duration_number(raw: &str) -> Option<i64> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<i64>().ok()
}

pub fn truncate_to_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

pub fn valid_youtube_video(video: &YoutubeVideo) -> bool {
    valid_youtube_video_id(&video.video_id)
        && video.title.len() <= crate::sync::MAX_TITLE_BYTES
        && video.channel_title.len() <= MAX_YOUTUBE_CHANNEL_BYTES
        && video.thumbnail_url.len() <= MAX_YOUTUBE_THUMBNAIL_BYTES
        && video
            .duration_ms
            .map(|duration| duration >= 0)
            .unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_url_forms() {
        let id = "dQw4w9WgXcQ";
        let forms = [
            "dQw4w9WgXcQ",
            "  dQw4w9WgXcQ  ",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=42s&list=PL123",
            "https://www.youtube.com/watch?list=PL123&v=dQw4w9WgXcQ",
            "http://youtube.com/watch?v=dQw4w9WgXcQ",
            "https://m.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ&si=abc",
            "https://youtu.be/dQw4w9WgXcQ",
            "https://youtu.be/dQw4w9WgXcQ?si=xyz&t=9",
            "youtu.be/dQw4w9WgXcQ",
            "www.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://www.youtube.com/shorts/dQw4w9WgXcQ",
            "https://www.youtube.com/shorts/dQw4w9WgXcQ?feature=share",
            "https://www.youtube.com/live/dQw4w9WgXcQ",
            "https://www.youtube.com/embed/dQw4w9WgXcQ",
            "https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ",
            "https://www.youtube.com/v/dQw4w9WgXcQ",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ#t=10",
        ];
        for form in forms {
            assert_eq!(
                parse_youtube_video_id(form).as_deref(),
                Some(id),
                "form {} must parse",
                form
            );
        }
        assert_eq!(
            parse_youtube_video_id("https://youtu.be/a-b_c123456").as_deref(),
            Some("a-b_c123456")
        );
    }

    #[test]
    fn rejects_garbage() {
        let bad = [
            "",
            "   ",
            "hello world",
            "dQw4w9WgXc",
            "dQw4w9WgXcQQ",
            "dQw4w9WgXc!",
            "https://example.com/watch?v=dQw4w9WgXcQ",
            "https://youtube.com.evil.example/watch?v=dQw4w9WgXcQ",
            "https://www.youtube.com/watch?v=short",
            "https://www.youtube.com/watch",
            "https://www.youtube.com/feed/subscriptions",
            "https://youtu.be/",
            "https://youtu.be/dQw4w9WgXc",
            "ftp://youtu.be/dQw4w9WgXcQ",
            "https://www.youtube.com/shorts/dQw4w9WgXcQ/extra",
            "javascript:alert(1)",
        ];
        for form in bad {
            assert_eq!(parse_youtube_video_id(form), None, "form {} must fail", form);
        }
    }

    #[test]
    fn duration_parsing() {
        assert_eq!(parse_iso8601_duration_ms("PT3M33S"), Some(213_000));
        assert_eq!(parse_iso8601_duration_ms("PT45S"), Some(45_000));
        assert_eq!(parse_iso8601_duration_ms("PT1H2M3S"), Some(3_723_000));
        assert_eq!(parse_iso8601_duration_ms("PT2H15M10S"), Some(8_110_000));
        assert_eq!(parse_iso8601_duration_ms("PT0S"), Some(0));
        assert_eq!(parse_iso8601_duration_ms("P1DT2H"), Some(93_600_000));
        assert_eq!(parse_iso8601_duration_ms("PT10M"), Some(600_000));
        assert_eq!(parse_iso8601_duration_ms(""), None);
        assert_eq!(parse_iso8601_duration_ms("3M33S"), None);
        assert_eq!(parse_iso8601_duration_ms("PT"), None);
        assert_eq!(parse_iso8601_duration_ms("PT3X"), None);
        assert_eq!(parse_iso8601_duration_ms("PT-5S"), None);
        assert_eq!(parse_iso8601_duration_ms("P1W"), None);
    }

    #[test]
    fn query_normalization() {
        assert_eq!(
            normalize_search_query("  Lofi   Beats  ").as_deref(),
            Some("lofi beats")
        );
        assert_eq!(normalize_search_query("").as_deref(), None);
        assert_eq!(normalize_search_query("   ").as_deref(), None);
        assert_eq!(normalize_search_query(&"x".repeat(300)).as_deref(), None);
        assert_eq!(
            normalize_search_query("Café Mix").as_deref(),
            Some("café mix")
        );
    }

    #[test]
    fn truncation_respects_char_boundaries() {
        let text = "héllo wörld";
        let cut = truncate_to_bytes(text, 3);
        assert!(cut.len() <= 3);
        assert_eq!(truncate_to_bytes("short", 100), "short");
    }
}
