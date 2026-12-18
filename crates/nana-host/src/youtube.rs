use nana_core::youtube::{
    normalize_search_query, parse_iso8601_duration_ms, parse_youtube_video_id, truncate_to_bytes,
    valid_youtube_video_id, YoutubeSearchResponse, YoutubeStatusResponse, YoutubeVideo,
    MAX_YOUTUBE_CHANNEL_BYTES, MAX_YOUTUBE_PAGE_TOKEN_BYTES, MAX_YOUTUBE_THUMBNAIL_BYTES,
    YOUTUBE_DEFAULT_BASE_URL, YOUTUBE_NOT_FOUND_CACHE_TTL_SECS, YOUTUBE_SEARCH_CACHE_TTL_SECS,
    YOUTUBE_SEARCH_DAILY_LIMIT, YOUTUBE_SEARCH_MAX_RESULTS, YOUTUBE_UNITS_DAILY_LIMIT,
    YOUTUBE_VIDEO_CACHE_TTL_SECS,
};
use nana_core::sync::MAX_TITLE_BYTES;
use rusqlite::params;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::time::Duration;

use crate::{now_seconds, HostState};

#[derive(Debug, Clone)]
pub struct YoutubeConfig {
    pub api_key: Option<String>,
    pub base_url: String,
    pub region_code: String,
    pub search_daily_limit: u32,
    pub units_daily_limit: u32,
    pub search_cache_ttl_secs: i64,
    pub video_cache_ttl_secs: i64,
    pub not_found_cache_ttl_secs: i64,
    pub request_timeout_secs: u64,
}

impl Default for YoutubeConfig {
    fn default() -> Self {
        Self {
            api_key: None,
            base_url: std::env::var("NANA_YOUTUBE_BASE_URL")
                .unwrap_or_else(|_| YOUTUBE_DEFAULT_BASE_URL.to_string()),
            region_code: std::env::var("NANA_YOUTUBE_REGION")
                .unwrap_or_else(|_| "ID".to_string()),
            search_daily_limit: YOUTUBE_SEARCH_DAILY_LIMIT,
            units_daily_limit: YOUTUBE_UNITS_DAILY_LIMIT,
            search_cache_ttl_secs: YOUTUBE_SEARCH_CACHE_TTL_SECS,
            video_cache_ttl_secs: YOUTUBE_VIDEO_CACHE_TTL_SECS,
            not_found_cache_ttl_secs: YOUTUBE_NOT_FOUND_CACHE_TTL_SECS,
            request_timeout_secs: 10,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YoutubeServiceError {
    NotConfigured,
    Quota,
    Upstream,
    NotFound,
    Invalid,
}

impl YoutubeServiceError {
    pub fn code(&self) -> &'static str {
        match self {
            YoutubeServiceError::NotConfigured => "not_configured",
            YoutubeServiceError::Quota => "quota",
            YoutubeServiceError::Upstream => "upstream",
            YoutubeServiceError::NotFound => "not_found",
            YoutubeServiceError::Invalid => "invalid",
        }
    }
}

pub fn valid_youtube_api_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 256
        && key
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\'')
}

#[derive(Debug, Deserialize)]
struct UpstreamSearchResponse {
    #[serde(default)]
    items: Vec<UpstreamSearchItem>,
    #[serde(rename = "nextPageToken")]
    next_page_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UpstreamSearchItem {
    id: UpstreamSearchId,
}

#[derive(Debug, Deserialize)]
struct UpstreamSearchId {
    #[serde(rename = "videoId")]
    video_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UpstreamVideosResponse {
    #[serde(default)]
    items: Vec<UpstreamVideoItem>,
}

#[derive(Debug, Deserialize)]
struct UpstreamVideoItem {
    id: String,
    snippet: UpstreamSnippet,
    #[serde(rename = "contentDetails")]
    content_details: Option<UpstreamContentDetails>,
    status: Option<UpstreamStatus>,
}

#[derive(Debug, Deserialize)]
struct UpstreamSnippet {
    #[serde(default)]
    title: String,
    #[serde(rename = "channelTitle", default)]
    channel_title: String,
    thumbnails: Option<UpstreamThumbnails>,
    #[serde(rename = "liveBroadcastContent", default)]
    live_broadcast_content: String,
}

#[derive(Debug, Deserialize)]
struct UpstreamThumbnails {
    default: Option<UpstreamThumbnail>,
    medium: Option<UpstreamThumbnail>,
    high: Option<UpstreamThumbnail>,
}

#[derive(Debug, Deserialize)]
struct UpstreamThumbnail {
    url: String,
}

#[derive(Debug, Deserialize)]
struct UpstreamContentDetails {
    duration: Option<String>,
    #[serde(rename = "regionRestriction")]
    region_restriction: Option<UpstreamRegionRestriction>,
}

#[derive(Debug, Deserialize)]
struct UpstreamRegionRestriction {
    allowed: Option<Vec<String>>,
    blocked: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
struct UpstreamStatus {
    embeddable: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct UpstreamErrorResponse {
    error: Option<UpstreamErrorDetail>,
}

#[derive(Debug, Deserialize)]
struct UpstreamErrorDetail {
    #[serde(default)]
    errors: Vec<UpstreamErrorEntry>,
}

#[derive(Debug, Deserialize)]
struct UpstreamErrorEntry {
    #[serde(default)]
    reason: String,
}

enum UpstreamFailure {
    Quota,
    Other,
}

fn build_video(item: &UpstreamVideoItem, region_code: &str) -> YoutubeVideo {
    let live_state = item.snippet.live_broadcast_content.as_str();
    let is_live = live_state == "live";
    let duration_ms = if live_state == "live" || live_state == "upcoming" {
        None
    } else {
        item.content_details
            .as_ref()
            .and_then(|details| details.duration.as_deref())
            .and_then(parse_iso8601_duration_ms)
    };
    let region_blocked = item
        .content_details
        .as_ref()
        .and_then(|details| details.region_restriction.as_ref())
        .map(|restriction| {
            let blocked = restriction
                .blocked
                .as_ref()
                .map(|list| list.iter().any(|code| code == region_code))
                .unwrap_or(false);
            let not_allowed = restriction
                .allowed
                .as_ref()
                .map(|list| !list.is_empty() && !list.iter().any(|code| code == region_code))
                .unwrap_or(false);
            blocked || not_allowed
        })
        .unwrap_or(false);
    let thumbnail_url = item
        .snippet
        .thumbnails
        .as_ref()
        .and_then(|thumbnails| {
            thumbnails
                .high
                .as_ref()
                .or(thumbnails.medium.as_ref())
                .or(thumbnails.default.as_ref())
        })
        .map(|thumbnail| thumbnail.url.clone())
        .unwrap_or_default();
    YoutubeVideo {
        video_id: item.id.clone(),
        title: truncate_to_bytes(&item.snippet.title, MAX_TITLE_BYTES),
        channel_title: truncate_to_bytes(&item.snippet.channel_title, MAX_YOUTUBE_CHANNEL_BYTES),
        duration_ms,
        is_live,
        thumbnail_url: truncate_to_bytes(&thumbnail_url, MAX_YOUTUBE_THUMBNAIL_BYTES),
        embeddable: item
            .status
            .as_ref()
            .and_then(|status| status.embeddable)
            .unwrap_or(true),
        region_blocked,
    }
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = ((month + 9) % 12) as i64;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { y + 1 } else { y }, month, day)
}

fn nth_sunday(year: i64, month: u32, n: u32) -> u32 {
    let first = days_from_civil(year, month, 1);
    let dow = (first + 4).rem_euclid(7);
    let first_sunday = 1 + ((7 - dow) % 7) as u32;
    first_sunday + 7 * (n - 1)
}

pub fn pacific_day_key(unix_secs: i64) -> String {
    let utc_days = unix_secs.div_euclid(86_400);
    let (year, _, _) = civil_from_days(utc_days);
    let dst_start = days_from_civil(year, 3, nth_sunday(year, 3, 2)) * 86_400 + 10 * 3_600;
    let dst_end = days_from_civil(year, 11, nth_sunday(year, 11, 1)) * 86_400 + 9 * 3_600;
    let offset = if unix_secs >= dst_start && unix_secs < dst_end {
        -7 * 3_600
    } else {
        -8 * 3_600
    };
    let local_days = (unix_secs + offset).div_euclid(86_400);
    let (local_year, local_month, local_day) = civil_from_days(local_days);
    format!("{:04}-{:02}-{:02}", local_year, local_month, local_day)
}

impl HostState {
    pub fn youtube_status(&self) -> YoutubeStatusResponse {
        YoutubeStatusResponse {
            configured: self.youtube_key_configured(),
        }
    }

    pub fn youtube_key_configured(&self) -> bool {
        self.youtube_key
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some()
    }

    pub fn set_youtube_api_key(&self, key: &str) -> bool {
        let key = key.trim();
        if !valid_youtube_api_key(key) {
            return false;
        }
        if let Some(path) = &self.youtube_key_path {
            if !write_key_file(path, key) {
                return false;
            }
        }
        let mut guard = self
            .youtube_key
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *guard = Some(key.to_string());
        true
    }

    fn youtube_key_value(&self) -> Option<String> {
        self.youtube_key
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn quota_counts(&self, day: &str) -> (i64, i64) {
        let db = self.lock_db();
        let _ = db.execute(
            "INSERT OR IGNORE INTO yt_quota (day, search_calls, units) VALUES (?1, 0, 0)",
            params![day],
        );
        db.query_row(
            "SELECT search_calls, units FROM yt_quota WHERE day = ?1",
            params![day],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
        )
        .unwrap_or((0, 0))
    }

    fn quota_add(&self, day: &str, search_delta: i64, units_delta: i64) {
        let db = self.lock_db();
        let _ = db.execute(
            "INSERT INTO yt_quota (day, search_calls, units) VALUES (?1, ?2, ?3)
             ON CONFLICT(day) DO UPDATE SET search_calls = search_calls + ?2, units = units + ?3",
            params![day, search_delta, units_delta],
        );
    }

    fn quota_mark_search_exhausted(&self, day: &str) {
        let limit = self.config.youtube.search_daily_limit as i64;
        let db = self.lock_db();
        let _ = db.execute(
            "INSERT INTO yt_quota (day, search_calls, units) VALUES (?1, ?2, 0)
             ON CONFLICT(day) DO UPDATE SET search_calls = MAX(search_calls, ?2)",
            params![day, limit],
        );
    }

    fn quota_mark_units_exhausted(&self, day: &str) {
        let limit = self.config.youtube.units_daily_limit as i64;
        let db = self.lock_db();
        let _ = db.execute(
            "INSERT INTO yt_quota (day, search_calls, units) VALUES (?1, 0, ?2)
             ON CONFLICT(day) DO UPDATE SET units = MAX(units, ?2)",
            params![day, limit],
        );
    }

    fn search_cache_get(&self, cache_key: &str) -> Option<(YoutubeSearchResponse, i64)> {
        let db = self.lock_db();
        let found = db
            .query_row(
                "SELECT response_json, fetched_at FROM yt_search_cache WHERE cache_key = ?1",
                params![cache_key],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .ok()?;
        let response: YoutubeSearchResponse = serde_json::from_str(&found.0).ok()?;
        Some((response, found.1))
    }

    fn search_cache_put(&self, cache_key: &str, response: &YoutubeSearchResponse, now: i64) {
        let json = match serde_json::to_string(response) {
            Ok(json) => json,
            Err(_) => return,
        };
        let db = self.lock_db();
        let _ = db.execute(
            "INSERT INTO yt_search_cache (cache_key, response_json, fetched_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(cache_key) DO UPDATE SET response_json = ?2, fetched_at = ?3",
            params![cache_key, json, now],
        );
    }

    fn video_cache_get(&self, video_id: &str) -> Option<(Option<YoutubeVideo>, i64)> {
        let db = self.lock_db();
        let found = db
            .query_row(
                "SELECT video_json, fetched_at FROM yt_video_cache WHERE video_id = ?1",
                params![video_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .ok()?;
        if found.0.is_empty() {
            return Some((None, found.1));
        }
        let video: YoutubeVideo = serde_json::from_str(&found.0).ok()?;
        Some((Some(video), found.1))
    }

    fn video_cache_put(&self, video: &YoutubeVideo, now: i64) {
        let json = match serde_json::to_string(video) {
            Ok(json) => json,
            Err(_) => return,
        };
        let db = self.lock_db();
        let _ = db.execute(
            "INSERT INTO yt_video_cache (video_id, video_json, fetched_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(video_id) DO UPDATE SET video_json = ?2, fetched_at = ?3",
            params![video.video_id, json, now],
        );
    }

    fn video_cache_put_missing(&self, video_id: &str, now: i64) {
        let db = self.lock_db();
        let _ = db.execute(
            "INSERT INTO yt_video_cache (video_id, video_json, fetched_at) VALUES (?1, '', ?2)
             ON CONFLICT(video_id) DO UPDATE SET video_json = '', fetched_at = ?2",
            params![video_id, now],
        );
    }

    async fn upstream_get<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        params: &[(&str, String)],
    ) -> Result<T, UpstreamFailure> {
        let url = format!(
            "{}{}",
            self.config.youtube.base_url.trim_end_matches('/'),
            path
        );
        let response = self
            .youtube_http
            .get(&url)
            .query(params)
            .timeout(Duration::from_secs(self.config.youtube.request_timeout_secs))
            .send()
            .await
            .map_err(|_| UpstreamFailure::Other)?;
        let status = response.status().as_u16();
        let text = response.text().await.map_err(|_| UpstreamFailure::Other)?;
        if status != 200 {
            if status == 403 {
                if let Ok(parsed) = serde_json::from_str::<UpstreamErrorResponse>(&text) {
                    let quota = parsed
                        .error
                        .map(|detail| {
                            detail.errors.iter().any(|entry| {
                                entry.reason == "quotaExceeded"
                                    || entry.reason == "dailyLimitExceeded"
                            })
                        })
                        .unwrap_or(false);
                    if quota {
                        return Err(UpstreamFailure::Quota);
                    }
                }
            }
            return Err(UpstreamFailure::Other);
        }
        serde_json::from_str::<T>(&text).map_err(|_| UpstreamFailure::Other)
    }

    async fn fetch_videos(
        &self,
        key: &str,
        day: &str,
        video_ids: &[String],
    ) -> Result<Vec<YoutubeVideo>, YoutubeServiceError> {
        let mut videos = Vec::new();
        for batch in video_ids.chunks(50) {
            let (_search_calls, units) = self.quota_counts(day);
            if units >= self.config.youtube.units_daily_limit as i64 {
                return Err(YoutubeServiceError::Quota);
            }
            let joined = batch.join(",");
            let response: UpstreamVideosResponse = match self
                .upstream_get(
                    "/videos",
                    &[
                        ("part", "snippet,contentDetails,status".to_string()),
                        ("id", joined),
                        ("key", key.to_string()),
                    ],
                )
                .await
            {
                Ok(response) => response,
                Err(UpstreamFailure::Quota) => {
                    self.quota_mark_units_exhausted(day);
                    return Err(YoutubeServiceError::Quota);
                }
                Err(UpstreamFailure::Other) => return Err(YoutubeServiceError::Upstream),
            };
            self.quota_add(day, 0, 1);
            let now = now_seconds();
            let mut by_id: std::collections::HashMap<String, YoutubeVideo> =
                std::collections::HashMap::new();
            for item in &response.items {
                if valid_youtube_video_id(&item.id) {
                    let video = build_video(item, &self.config.youtube.region_code);
                    self.video_cache_put(&video, now);
                    by_id.insert(video.video_id.clone(), video);
                }
            }
            for video_id in batch {
                match by_id.get(video_id) {
                    Some(video) => videos.push(video.clone()),
                    None => self.video_cache_put_missing(video_id, now),
                }
            }
        }
        Ok(videos)
    }

    pub async fn youtube_search(
        &self,
        query: &str,
        page_token: Option<&str>,
    ) -> Result<YoutubeSearchResponse, YoutubeServiceError> {
        let normalized = normalize_search_query(query).ok_or(YoutubeServiceError::Invalid)?;
        let token = page_token.unwrap_or("");
        if token.len() > MAX_YOUTUBE_PAGE_TOKEN_BYTES {
            return Err(YoutubeServiceError::Invalid);
        }
        let cache_key = nana_core::to_hex(&Sha256::digest(
            format!("{}\n{}", normalized, token).as_bytes(),
        ));
        let now = now_seconds();
        let cached = self.search_cache_get(&cache_key);
        if let Some((response, fetched_at)) = &cached {
            if now - *fetched_at < self.config.youtube.search_cache_ttl_secs {
                let mut fresh = response.clone();
                fresh.stale = false;
                return Ok(fresh);
            }
        }
        let key = self
            .youtube_key_value()
            .ok_or(YoutubeServiceError::NotConfigured)?;
        let day = pacific_day_key(now);
        let (search_calls, _units) = self.quota_counts(&day);
        if search_calls >= self.config.youtube.search_daily_limit as i64 {
            return match cached {
                Some((mut response, _)) => {
                    response.stale = true;
                    Ok(response)
                }
                None => Err(YoutubeServiceError::Quota),
            };
        }
        let mut params: Vec<(&str, String)> = vec![
            ("part", "snippet".to_string()),
            ("type", "video".to_string()),
            ("maxResults", YOUTUBE_SEARCH_MAX_RESULTS.to_string()),
            ("q", normalized.clone()),
            ("safeSearch", "none".to_string()),
            ("key", key.clone()),
        ];
        if !token.is_empty() {
            params.push(("pageToken", token.to_string()));
        }
        let search: UpstreamSearchResponse = match self.upstream_get("/search", &params).await {
            Ok(search) => search,
            Err(UpstreamFailure::Quota) => {
                self.quota_mark_search_exhausted(&day);
                return match cached {
                    Some((mut response, _)) => {
                        response.stale = true;
                        Ok(response)
                    }
                    None => Err(YoutubeServiceError::Quota),
                };
            }
            Err(UpstreamFailure::Other) => return Err(YoutubeServiceError::Upstream),
        };
        self.quota_add(&day, 1, 1);
        let mut video_ids: Vec<String> = Vec::new();
        for item in &search.items {
            if let Some(video_id) = &item.id.video_id {
                if valid_youtube_video_id(video_id) && !video_ids.contains(video_id) {
                    video_ids.push(video_id.clone());
                }
            }
        }
        let videos = match self.fetch_videos(&key, &day, &video_ids).await {
            Ok(videos) => videos,
            Err(YoutubeServiceError::Quota) => {
                return match cached {
                    Some((mut response, _)) => {
                        response.stale = true;
                        Ok(response)
                    }
                    None => Err(YoutubeServiceError::Quota),
                }
            }
            Err(error) => return Err(error),
        };
        let response = YoutubeSearchResponse {
            items: videos,
            next_page_token: search.next_page_token.filter(|value| {
                !value.is_empty() && value.len() <= MAX_YOUTUBE_PAGE_TOKEN_BYTES
            }),
            stale: false,
        };
        self.search_cache_put(&cache_key, &response, now_seconds());
        Ok(response)
    }

    pub async fn youtube_resolve(
        &self,
        url_or_id: &str,
    ) -> Result<YoutubeVideo, YoutubeServiceError> {
        let video_id =
            parse_youtube_video_id(url_or_id).ok_or(YoutubeServiceError::Invalid)?;
        let now = now_seconds();
        let cached = self.video_cache_get(&video_id);
        if let Some((video, fetched_at)) = &cached {
            match video {
                Some(video) => {
                    if now - *fetched_at < self.config.youtube.video_cache_ttl_secs {
                        return Ok(video.clone());
                    }
                }
                None => {
                    if now - *fetched_at < self.config.youtube.not_found_cache_ttl_secs {
                        return Err(YoutubeServiceError::NotFound);
                    }
                }
            }
        }
        let key = self
            .youtube_key_value()
            .ok_or(YoutubeServiceError::NotConfigured)?;
        let day = pacific_day_key(now);
        let videos = match self.fetch_videos(&key, &day, &[video_id.clone()]).await {
            Ok(videos) => videos,
            Err(YoutubeServiceError::Quota) => {
                return match cached {
                    Some((Some(video), _)) => Ok(video),
                    Some((None, _)) => Err(YoutubeServiceError::NotFound),
                    None => Err(YoutubeServiceError::Quota),
                }
            }
            Err(error) => return Err(error),
        };
        match videos.into_iter().next() {
            Some(video) => Ok(video),
            None => Err(YoutubeServiceError::NotFound),
        }
    }
}

fn write_key_file(path: &std::path::Path, key: &str) -> bool {
    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return false;
        }
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(_) => return false,
    };
    use std::io::Write;
    file.write_all(key.as_bytes()).is_ok() && file.write_all(b"\n").is_ok()
}

pub fn load_youtube_key(
    config_key: &Option<String>,
    key_path: Option<&std::path::Path>,
) -> Option<String> {
    if let Some(key) = config_key {
        let trimmed = key.trim();
        if valid_youtube_api_key(trimmed) {
            return Some(trimmed.to_string());
        }
    }
    if let Ok(env_key) = std::env::var("NANA_YOUTUBE_API_KEY") {
        let trimmed = env_key.trim();
        if valid_youtube_api_key(trimmed) {
            return Some(trimmed.to_string());
        }
    }
    if let Some(path) = key_path {
        if let Ok(content) = std::fs::read_to_string(path) {
            let trimmed = content.trim();
            if valid_youtube_api_key(trimmed) {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unix(year: i64, month: u32, day: u32, hour: i64, minute: i64, second: i64) -> i64 {
        days_from_civil(year, month, day) * 86_400 + hour * 3_600 + minute * 60 + second
    }

    #[test]
    fn pacific_day_boundaries() {
        assert_eq!(pacific_day_key(unix(2026, 1, 15, 7, 59, 59)), "2026-01-14");
        assert_eq!(pacific_day_key(unix(2026, 1, 15, 8, 0, 0)), "2026-01-15");
        assert_eq!(pacific_day_key(unix(2026, 7, 15, 6, 59, 59)), "2026-07-14");
        assert_eq!(pacific_day_key(unix(2026, 7, 15, 7, 0, 0)), "2026-07-15");
        assert_eq!(pacific_day_key(unix(2026, 1, 1, 7, 59, 59)), "2025-12-31");
        assert_eq!(pacific_day_key(unix(2026, 1, 1, 8, 0, 0)), "2026-01-01");
        assert_eq!(pacific_day_key(0), "1969-12-31");
    }

    #[test]
    fn pacific_dst_transitions_2026() {
        assert_eq!(nth_sunday(2026, 3, 2), 8);
        assert_eq!(nth_sunday(2026, 11, 1), 1);
        assert_eq!(pacific_day_key(unix(2026, 3, 8, 9, 59, 59)), "2026-03-08");
        assert_eq!(pacific_day_key(unix(2026, 3, 8, 10, 0, 0)), "2026-03-08");
        assert_eq!(pacific_day_key(unix(2026, 3, 9, 6, 59, 59)), "2026-03-08");
        assert_eq!(pacific_day_key(unix(2026, 3, 9, 7, 0, 0)), "2026-03-09");
        assert_eq!(pacific_day_key(unix(2026, 11, 1, 8, 59, 59)), "2026-11-01");
        assert_eq!(pacific_day_key(unix(2026, 11, 2, 7, 59, 59)), "2026-11-01");
        assert_eq!(pacific_day_key(unix(2026, 11, 2, 8, 0, 0)), "2026-11-02");
    }

    #[test]
    fn civil_roundtrip() {
        for (year, month, day) in [(1970, 1, 1), (2026, 12, 19), (2000, 2, 29), (2024, 2, 29)] {
            assert_eq!(civil_from_days(days_from_civil(year, month, day)), (year, month, day));
        }
    }

    #[test]
    fn api_key_validation() {
        assert!(valid_youtube_api_key("AIzaSyExampleKey-123_ABC"));
        assert!(!valid_youtube_api_key(""));
        assert!(!valid_youtube_api_key("has space"));
        assert!(!valid_youtube_api_key("line\nbreak"));
        assert!(!valid_youtube_api_key(&"x".repeat(257)));
    }
}
