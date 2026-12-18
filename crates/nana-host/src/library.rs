use nana_core::media::{file_id_for, is_video_extension, TranscodeKind};
use std::{
    env,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::UNIX_EPOCH,
};

#[derive(Debug, Clone)]
pub struct LibraryConfig {
    pub video_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
}

impl LibraryConfig {
    pub fn new(video_dir: PathBuf, cache_dir: PathBuf) -> Self {
        Self {
            video_dir,
            cache_dir,
            ffmpeg: locate_tool("ffmpeg", "NANA_FFMPEG"),
            ffprobe: locate_tool("ffprobe", "NANA_FFPROBE"),
        }
    }

    pub fn from_env() -> Self {
        let video_dir = env::var("NANA_VIDEO_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| default_video_dir());
        let cache_dir = env::var("NANA_CACHE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("nana-cache"));
        Self::new(video_dir, cache_dir)
    }

    pub fn thumbnail_dir(&self) -> PathBuf {
        self.cache_dir.join("thumbs")
    }

    pub fn transcode_dir(&self) -> PathBuf {
        self.cache_dir.join("transcoded")
    }

    pub fn thumbnail_path(&self, file_id: &str) -> PathBuf {
        self.thumbnail_dir().join(format!("{}.jpg", file_id))
    }

    pub fn transcoded_path(&self, file_id: &str) -> PathBuf {
        self.transcode_dir().join(format!("{}.mp4", file_id))
    }
}

impl Default for LibraryConfig {
    fn default() -> Self {
        Self::from_env()
    }
}

fn default_video_dir() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from("C:\\nanaimut")
    } else {
        PathBuf::from("nanaimut")
    }
}

pub(crate) fn locate_tool(name: &str, env_key: &str) -> Option<PathBuf> {
    if let Ok(value) = env::var(env_key) {
        let candidate = PathBuf::from(value);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let exe_name = if cfg!(windows) {
        format!("{}.exe", name)
    } else {
        name.to_string()
    };
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join(&exe_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Ok(path_var) = env::var("PATH") {
        for dir in env::split_paths(&path_var) {
            let candidate = dir.join(&exe_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[derive(Debug, Clone)]
pub struct ScannedFile {
    pub file_id: String,
    pub relative_path: String,
    pub absolute_path: PathBuf,
    pub title: String,
    pub extension: String,
    pub size_bytes: u64,
    pub mtime_secs: i64,
}

pub fn scan_video_dir(video_dir: &Path) -> Vec<ScannedFile> {
    let mut found = Vec::new();
    let mut stack = vec![video_dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(_) => continue,
            };
            if file_type.is_dir() {
                stack.push(path);
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            let extension = match path.extension().and_then(|value| value.to_str()) {
                Some(extension) if is_video_extension(extension) => {
                    extension.to_ascii_lowercase()
                }
                _ => continue,
            };
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(_) => continue,
            };
            let size_bytes = metadata.len();
            let mtime_secs = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_secs() as i64)
                .unwrap_or(0);
            let relative = match path.strip_prefix(video_dir) {
                Ok(relative) => relative.to_string_lossy().replace('\\', "/"),
                Err(_) => continue,
            };
            let title = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().to_string())
                .unwrap_or_default();
            found.push(ScannedFile {
                file_id: file_id_for(&relative, size_bytes, mtime_secs),
                relative_path: relative,
                absolute_path: path,
                title,
                extension,
                size_bytes,
                mtime_secs,
            });
        }
    }
    found.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    found
}

#[derive(Debug, Clone, Default)]
pub struct ProbeInfo {
    pub duration_ms: Option<i64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
}

pub fn probe_file(ffprobe: &Path, path: &Path) -> Option<ProbeInfo> {
    let output = Command::new(ffprobe)
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_type,codec_name,width,height",
            "-show_entries",
            "format=duration",
            "-of",
            "json",
        ])
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    let mut info = ProbeInfo::default();
    if let Some(streams) = value.get("streams").and_then(|streams| streams.as_array()) {
        for stream in streams {
            let codec_type = stream
                .get("codec_type")
                .and_then(|value| value.as_str())
                .unwrap_or_default();
            let codec_name = stream
                .get("codec_name")
                .and_then(|value| value.as_str())
                .map(|value| value.to_string());
            match codec_type {
                "video" if info.video_codec.is_none() => {
                    info.video_codec = codec_name;
                    info.width = stream
                        .get("width")
                        .and_then(|value| value.as_u64())
                        .map(|value| value as u32);
                    info.height = stream
                        .get("height")
                        .and_then(|value| value.as_u64())
                        .map(|value| value as u32);
                }
                "audio" if info.audio_codec.is_none() => {
                    info.audio_codec = codec_name;
                }
                _ => {}
            }
        }
    }
    if let Some(duration) = value
        .get("format")
        .and_then(|format| format.get("duration"))
        .and_then(|duration| duration.as_str())
        .and_then(|duration| duration.parse::<f64>().ok())
    {
        if duration.is_finite() && duration >= 0.0 {
            info.duration_ms = Some((duration * 1000.0) as i64);
        }
    }
    Some(info)
}

pub fn generate_thumbnail(
    ffmpeg: &Path,
    source: &Path,
    destination: &Path,
    duration_ms: Option<i64>,
) -> bool {
    if let Some(parent) = destination.parent() {
        if fs::create_dir_all(parent).is_err() {
            return false;
        }
    }
    let primary_secs = match duration_ms {
        Some(duration) if duration > 0 => (duration as f64 / 1000.0 * 0.1).max(0.5),
        _ => 5.0,
    };
    for seek_secs in [primary_secs, 1.0, 0.0] {
        let status = Command::new(ffmpeg)
            .args(["-v", "error", "-ss"])
            .arg(format!("{:.3}", seek_secs))
            .arg("-i")
            .arg(source)
            .args(["-frames:v", "1", "-vf", "scale=320:-2", "-q:v", "4", "-y"])
            .arg(destination)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if let Ok(status) = status {
            if status.success() && is_jpeg_file(destination) {
                return true;
            }
        }
        let _ = fs::remove_file(destination);
    }
    false
}

fn is_jpeg_file(path: &Path) -> bool {
    match fs::read(path) {
        Ok(bytes) => bytes.len() > 3 && bytes[0] == 0xFF && bytes[1] == 0xD8,
        Err(_) => false,
    }
}

pub fn h264_encoder(ffmpeg: &Path) -> Option<&'static str> {
    let output = Command::new(ffmpeg)
        .args(["-hide_banner", "-encoders"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    for candidate in ["libx264", "libopenh264", "mpeg4"] {
        if text.lines().any(|line| {
            let trimmed = line.trim_start();
            trimmed
                .split_whitespace()
                .nth(1)
                .map(|name| name == candidate)
                .unwrap_or(false)
        }) {
            return Some(candidate);
        }
    }
    None
}

pub fn run_transcode(
    ffmpeg: &Path,
    source: &Path,
    destination: &Path,
    kind: TranscodeKind,
) -> bool {
    if kind == TranscodeKind::None {
        return false;
    }
    if let Some(parent) = destination.parent() {
        if fs::create_dir_all(parent).is_err() {
            return false;
        }
    }
    let temporary = destination.with_extension("tmp.mp4");
    let mut command = Command::new(ffmpeg);
    command.args(["-v", "error", "-i"]).arg(source);
    match kind {
        TranscodeKind::Remux => {
            command.args(["-map", "0:v:0", "-map", "0:a?", "-c", "copy"]);
        }
        TranscodeKind::Full => {
            let encoder = match h264_encoder(ffmpeg) {
                Some(encoder) => encoder,
                None => return false,
            };
            command.args(["-map", "0:v:0", "-map", "0:a?", "-c:v", encoder]);
            if encoder == "libx264" {
                command.args(["-preset", "veryfast", "-crf", "23"]);
            }
            command.args(["-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "160k"]);
        }
        TranscodeKind::None => return false,
    }
    let status = command
        .args(["-movflags", "+faststart", "-y"])
        .arg(&temporary)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match status {
        Ok(status) if status.success() => {
            let size_ok = fs::metadata(&temporary)
                .map(|metadata| metadata.len() > 0)
                .unwrap_or(false);
            if size_ok && fs::rename(&temporary, destination).is_ok() {
                return true;
            }
            let _ = fs::remove_file(&temporary);
            false
        }
        _ => {
            let _ = fs::remove_file(&temporary);
            false
        }
    }
}
