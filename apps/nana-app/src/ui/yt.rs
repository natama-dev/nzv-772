use crate::runtime::{YtCommand, YtShared};
use dioxus::prelude::*;
use nana_client::youtube::{PlayerEvent, PlayerState};
use std::sync::{Arc, Mutex};

const INIT_JS: &str = r#"
return (function(){
  if (window.__nanaYt) { return "ready"; }
  window.__nanaYt = {ready:false, apiReady:false, player:null, events:[], pending:null, state:-1, quality:"", qualities:[], muted:false, volume:100, failed:false};
  var tag = document.createElement("script");
  tag.src = "https://www.youtube.com/iframe_api";
  tag.onerror = function(){ window.__nanaYt.failed = true; };
  document.head.appendChild(tag);
  window.onYouTubeIframeAPIReady = function(){
    window.__nanaYt.apiReady = true;
    if (window.__nanaYt.pending) { window.__nanaYtCreate(); }
  };
  window.__nanaYtCreate = function(){
    var p = window.__nanaYt.pending;
    if (!p || !window.__nanaYt.apiReady) { return; }
    var host = document.getElementById("nana-yt-player");
    if (!host) { return; }
    if (window.__nanaYt.player) {
      try { window.__nanaYt.player.loadVideoById({videoId:p.videoId, startSeconds:p.start}); } catch(e) {}
      window.__nanaYt.pending = null;
      return;
    }
    window.__nanaYt.player = new YT.Player("nana-yt-player", {
      width: "100%",
      height: "100%",
      videoId: p.videoId,
      playerVars: {autoplay:0, controls:0, playsinline:1, rel:0, modestbranding:1, enablejsapi:1, origin: window.location.origin, start: Math.floor(p.start)},
      events: {
        onReady: function(e){
          window.__nanaYt.ready = true;
          try { window.__nanaYt.qualities = e.target.getAvailableQualityLevels() || []; } catch(err) {}
          try { window.__nanaYt.quality = e.target.getPlaybackQuality() || ""; } catch(err) {}
          window.__nanaYt.events.push({t:"ready"});
        },
        onStateChange: function(e){
          window.__nanaYt.state = e.data;
          window.__nanaYt.events.push({t:"state", s:e.data});
          try { window.__nanaYt.qualities = e.target.getAvailableQualityLevels() || window.__nanaYt.qualities; } catch(err) {}
          try { window.__nanaYt.quality = e.target.getPlaybackQuality() || window.__nanaYt.quality; } catch(err) {}
        },
        onError: function(e){
          window.__nanaYt.events.push({t:"error", code:e.data});
        },
        onPlaybackQualityChange: function(e){
          window.__nanaYt.quality = e.data;
        }
      }
    });
    window.__nanaYt.pending = null;
  };
  return "init";
})()
"#;

fn command_js(command: &YtCommand) -> String {
    match command {
        YtCommand::Load { video_id, start_ms } => format!(
            "return (function(){{ if(!window.__nanaYt){{return;}} window.__nanaYt.pending={{videoId:{:?}, start:{}}}; if(window.__nanaYtCreate){{window.__nanaYtCreate();}} }})()",
            video_id,
            (*start_ms as f64) / 1000.0
        ),
        YtCommand::Play => "return (function(){ try{ window.__nanaYt.player.playVideo(); }catch(e){} })()".to_string(),
        YtCommand::Pause => "return (function(){ try{ window.__nanaYt.player.pauseVideo(); }catch(e){} })()".to_string(),
        YtCommand::Seek(position_ms) => format!(
            "return (function(){{ try{{ window.__nanaYt.player.seekTo({}, true); }}catch(e){{}} }})()",
            (*position_ms as f64) / 1000.0
        ),
        YtCommand::SetRate(rate_milli) => format!(
            "return (function(){{ try{{ window.__nanaYt.player.setPlaybackRate({}); }}catch(e){{}} }})()",
            (*rate_milli as f64) / 1000.0
        ),
        YtCommand::SetQuality(quality) => format!(
            "return (function(){{ try{{ window.__nanaYt.player.setPlaybackQuality({:?}); }}catch(e){{}} }})()",
            quality
        ),
        YtCommand::SetVolume(volume) => format!(
            "return (function(){{ try{{ window.__nanaYt.player.setVolume({}); }}catch(e){{}} }})()",
            volume.min(&100)
        ),
        YtCommand::SetMuted(muted) => {
            if *muted {
                "return (function(){ try{ window.__nanaYt.player.mute(); }catch(e){} })()".to_string()
            } else {
                "return (function(){ try{ window.__nanaYt.player.unMute(); }catch(e){} })()".to_string()
            }
        }
    }
}

const POLL_JS: &str = r#"
return (function(){
  if (!window.__nanaYt) { return JSON.stringify({ready:false, failed:false, state:-1, pos:0, dur:0, rate:1, quality:"", qualities:[], events:[]}); }
  var y = window.__nanaYt;
  var pos = 0, dur = 0, rate = 1;
  try { if (y.player && y.player.getCurrentTime) { pos = y.player.getCurrentTime() || 0; } } catch(e) {}
  try { if (y.player && y.player.getDuration) { dur = y.player.getDuration() || 0; } } catch(e) {}
  try { if (y.player && y.player.getPlaybackRate) { rate = y.player.getPlaybackRate() || 1; } } catch(e) {}
  var events = y.events.splice(0, y.events.length);
  return JSON.stringify({ready:!!y.ready, failed:!!y.failed, state:y.state, pos:pos, dur:dur, rate:rate, quality:y.quality || "", qualities:y.qualities || [], events:events});
})()
"#;

#[derive(serde::Deserialize)]
struct YtPoll {
    ready: bool,
    failed: bool,
    state: i32,
    pos: f64,
    dur: f64,
    rate: f64,
    quality: String,
    qualities: Vec<String>,
    events: Vec<YtPollEvent>,
}

#[derive(serde::Deserialize)]
struct YtPollEvent {
    t: String,
    #[serde(default)]
    s: i32,
    #[serde(default)]
    code: i32,
}

fn map_state(state: i32) -> PlayerState {
    match state {
        0 => PlayerState::Ended,
        1 => PlayerState::Playing,
        2 => PlayerState::Paused,
        3 => PlayerState::Buffering,
        5 => PlayerState::Paused,
        _ => PlayerState::Loading,
    }
}

pub async fn tick() {
    let shared: Arc<Mutex<YtShared>> = super::yt_shared();
    let commands: Vec<YtCommand> = {
        match shared.lock() {
            Ok(mut guard) => std::mem::take(&mut guard.commands),
            Err(_) => Vec::new(),
        }
    };
    let _ = document::eval(INIT_JS).await;
    for command in &commands {
        let _ = document::eval(&command_js(command)).await;
    }
    let result = document::eval(POLL_JS).await;
    let text = match result {
        Ok(value) => match value {
            serde_json::Value::String(text) => text,
            other => other.to_string(),
        },
        Err(_) => return,
    };
    let poll: YtPoll = match serde_json::from_str(&text) {
        Ok(poll) => poll,
        Err(_) => return,
    };
    if let Ok(mut guard) = shared.lock() {
        if poll.failed && !poll.ready {
            guard.state = PlayerState::Error(0);
        } else if poll.ready {
            guard.state = map_state(poll.state);
        }
        guard.position_ms = (poll.pos * 1000.0) as i64;
        guard.duration_ms = (poll.dur * 1000.0) as i64;
        guard.rate_milli = (poll.rate * 1000.0).round().max(1.0) as u32;
        if !poll.qualities.is_empty() {
            guard.qualities = poll.qualities.clone();
        }
        if !poll.quality.is_empty() {
            guard.current_quality = poll.quality.clone();
        }
        for event in &poll.events {
            match event.t.as_str() {
                "ready" => guard.events.push(PlayerEvent::Ready),
                "error" => {
                    guard.state = PlayerState::Error(event.code);
                    guard.events.push(PlayerEvent::Error(event.code));
                }
                "state" => match event.s {
                    0 => guard.events.push(PlayerEvent::Ended),
                    1 => guard.events.push(PlayerEvent::Playing),
                    2 => guard.events.push(PlayerEvent::Paused),
                    3 => guard.events.push(PlayerEvent::Buffering),
                    _ => {}
                },
                _ => {}
            }
        }
    };
}

pub async fn retry_init() {
    let _ = document::eval("return (function(){ window.__nanaYt = null; })()").await;
    let _ = document::eval(INIT_JS).await;
}
