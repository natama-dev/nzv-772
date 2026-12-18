use super::{app_state, send, Tab};
use crate::bridge;
use crate::logic::danmaku::DanmakuBoard;
use crate::logic::format::{format_duration_ms, format_progress, format_rate};
use crate::logic::watch_logic::{ControlsState, SkipDialog, TapOutcome, TapSide, TapTracker};
use crate::runtime::{self, UiCommand};
use dioxus::prelude::*;
use std::collections::HashSet;

const RATES: [u32; 7] = [500, 750, 1000, 1250, 1500, 1750, 2000];
const EMOTES: [&str; 6] = ["❤️", "😂", "😮", "👏", "🔥", "🥺"];

pub async fn sync_player_rect() {
    let script = r#"
return (function(){
  var el = document.getElementById("nana-video-wrap");
  if (!el) { return JSON.stringify({ok:false}); }
  var r = el.getBoundingClientRect();
  return JSON.stringify({ok:true, x:r.left, y:r.top, w:r.width, h:r.height, dpr:window.devicePixelRatio || 1});
})()
"#;
    let result = document::eval(script).await;
    let text = match result {
        Ok(serde_json::Value::String(text)) => text,
        Ok(other) => other.to_string(),
        Err(_) => return,
    };
    #[derive(serde::Deserialize)]
    struct Rect {
        ok: bool,
        #[serde(default)]
        x: f64,
        #[serde(default)]
        y: f64,
        #[serde(default)]
        w: f64,
        #[serde(default)]
        h: f64,
        #[serde(default = "default_dpr")]
        dpr: f64,
    }
    fn default_dpr() -> f64 {
        1.0
    }
    let rect: Rect = match serde_json::from_str(&text) {
        Ok(rect) => rect,
        Err(_) => return,
    };
    if !rect.ok || rect.w <= 0.0 || rect.h <= 0.0 {
        bridge::player_set_rect(0, 0, 0, 0, false);
        return;
    }
    bridge::player_set_rect(
        (rect.x * rect.dpr).round() as i32,
        (rect.y * rect.dpr).round() as i32,
        (rect.w * rect.dpr).round() as i32,
        (rect.h * rect.dpr).round() as i32,
        true,
    );
}

#[component]
pub fn WatchScreen() -> Element {
    let mut state = app_state();
    let snapshot = state.snap.read().clone();
    let tick = *state.tick.read();
    let _ = tick;
    let now = runtime::now_ms();
    let mut controls = use_signal(ControlsState::new);
    let mut taps = use_signal(TapTracker::new);
    let mut fullscreen = use_signal(|| false);
    let mut show_settings = use_signal(|| false);
    let mut muted = use_signal(|| false);
    let mut volume = use_signal(|| 100u32);
    let mut brightness = use_signal(|| 80u32);
    let mut chat_input = use_signal(String::new);
    let mut recording = use_signal(|| None::<i64>);
    let mut fs_chat_open = use_signal(|| false);
    let mut danmaku = use_signal(DanmakuBoard::default);
    let mut seen_chat = use_signal(HashSet::<String>::new);
    let mut seek_flash = use_signal(|| None::<(TapSide, i64)>);
    let mut yt_retry_at = use_signal(|| 0i64);

    let in_session = snapshot.in_session;
    use_effect(move || {
        bridge::set_keep_screen_on(in_session);
    });

    {
        let mut board = danmaku.write();
        board.set_suppressed(*fs_chat_open.read());
        if *fs_chat_open.read() {
            board.mark_read();
        }
        let mut seen = seen_chat.write();
        for row in &snapshot.chat {
            if seen.insert(row.id.clone()) {
                if let Some(text) = &row.text {
                    if *fullscreen.read() || *fs_chat_open.read() {
                        board.push(text, !row.mine, now);
                    } else if !row.mine {
                        board.set_suppressed(true);
                        board.push(text, true, now);
                        board.set_suppressed(*fs_chat_open.read());
                    }
                }
            }
        }
    }
    let danmaku_items = danmaku.write().active(now);
    let danmaku_board = danmaku.read().clone();
    let unread = danmaku.read().unread();
    let controls_visible = controls
        .read()
        .visible(now, snapshot.local_playing || snapshot.shared_playing);
    let controls_locked = controls.read().locked();
    let duration = if snapshot.local_duration_ms > 0 {
        snapshot.local_duration_ms
    } else {
        snapshot.current_duration_ms.unwrap_or(0)
    };
    let position = snapshot.local_position_ms;
    let progress_label =
        format_progress(position, if duration > 0 { Some(duration) } else { None });
    let progress_percent = if duration > 0 {
        (position as f64 / duration as f64 * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };
    let has_item = snapshot.current_item_id.is_some();
    let is_youtube = snapshot.current_is_youtube;
    let wrap_class = if *fullscreen.read() || snapshot.in_pip {
        "video-wrap fs"
    } else {
        "video-wrap"
    };
    let active_reactions: Vec<_> = snapshot
        .reactions
        .iter()
        .filter(|row| now - row.at_ms < 2_200)
        .cloned()
        .collect();
    let flash = seek_flash.read().clone();
    let flash_active = flash.map(|(_, at)| now - at < 700).unwrap_or(false);

    rsx! {
        if !snapshot.in_pip {
            div { class: "bar",
                b { "Watch Room" }
                super::widgets::PartnerPresence { online: snapshot.partner_online, name: snapshot.partner_name.clone() }
            }
        }
        if !in_session {
            div { class: "cont", style: "text-align:center",
                h3 { "No active session" }
                if snapshot.invited {
                    p { class: "st", "{snapshot.partner_name} invited you to watch." }
                    button { class: "bigbtn",
                        onclick: move |_| send(UiCommand::JoinSession),
                        "Join Watch Room"
                    }
                } else {
                    p { class: "st", "Start a session and your partner gets an invite." }
                    button { class: "bigbtn",
                        onclick: move |_| send(UiCommand::StartSession),
                        "Start Session"
                    }
                }
            }
        }
        div { class: "{wrap_class}", id: "nana-video-wrap",
            if is_youtube && has_item {
                div { class: "yt-box",
                    div { id: "nana-yt-player", style: "width:100%;height:100%" }
                }
            } else if !has_item {
                div { class: "video-ph",
                    div { class: "vtitle", "Pick something to watch" }
                    div { class: "row", style: "margin-top:4px",
                        button { class: "btn main",
                            onclick: move |_| {
                                send(UiCommand::FetchLibrary);
                                state.tab.set(Tab::Library);
                            },
                            "Local Library"
                        }
                        button { class: "btn",
                            onclick: move |_| state.tab.set(Tab::Queue),
                            "Queue"
                        }
                    }
                }
            }
            if snapshot.local_buffering && has_item {
                div { class: "catch", "Catching up…" }
            }
            if has_item && in_session && !snapshot.shared_playing && !snapshot.local_buffering {
                div { class: "pausedby", "Paused" }
            }
            if *fullscreen.read() && !*fs_chat_open.read() {
                div { class: "danmaku",
                    for item in danmaku_items.clone() {
                        {
                            let x = danmaku_board.translate_x_percent(&item, now);
                            let top = item.lane as f64 * 17.0;
                            rsx! {
                                div {
                                    class: if item.from_partner { "dm partner" } else { "dm" },
                                    style: "top:{top}%;transform:translateX({x}vw)",
                                    key: "{item.id}",
                                    "{item.text}"
                                }
                            }
                        }
                    }
                }
            }
            for (index, reaction) in active_reactions.iter().enumerate() {
                div {
                    class: "floaty",
                    style: "left:{14 + (index * 13) % 68}%",
                    key: "{reaction.seq}",
                    "{reaction.emote}"
                }
            }
            if flash_active {
                if let Some((side, _)) = flash {
                    div {
                        class: "catch",
                        style: if side == TapSide::Left { "left:12%;top:44%" } else { "left:auto;right:12%;top:44%" },
                        if side == TapSide::Left { "−10s" } else { "+10s" }
                    }
                }
            }
            if has_item && !controls_locked {
                div { class: "tapzones",
                    div {
                        onclick: move |_| {
                            let now = runtime::now_ms();
                            match taps.write().register_tap(TapSide::Left, now) {
                                TapOutcome::Single => controls.write().on_tap(now, snapshot.local_playing),
                                TapOutcome::DoubleSeek { delta_ms, .. } => {
                                    send(UiCommand::SeekBy(delta_ms));
                                    seek_flash.set(Some((TapSide::Left, now)));
                                    controls.write().on_interact(now);
                                }
                            }
                        }
                    }
                    div {
                        onclick: move |_| {
                            let now = runtime::now_ms();
                            match taps.write().register_tap(TapSide::Right, now) {
                                TapOutcome::Single => controls.write().on_tap(now, snapshot.local_playing),
                                TapOutcome::DoubleSeek { delta_ms, .. } => {
                                    send(UiCommand::SeekBy(delta_ms));
                                    seek_flash.set(Some((TapSide::Right, now)));
                                    controls.write().on_interact(now);
                                }
                            }
                        }
                    }
                }
            }
            if controls_locked {
                button { class: "lockbtn",
                    onclick: move |_| {
                        controls.write().set_locked(false, runtime::now_ms());
                    },
                    "🔓 Unlock controls"
                }
            }
            if has_item && controls_visible && !snapshot.in_pip {
                div { class: "ovl",
                    div { class: "ovl-top",
                        span { class: "ovl-title", "{snapshot.current_title}" }
                        div { style: "display:flex;gap:6px",
                            button { class: "chipbtn",
                                onclick: move |_| {
                                    controls.write().on_interact(runtime::now_ms());
                                    send(UiCommand::RequestSkip);
                                },
                                "Next ⏭"
                            }
                            if *fullscreen.read() {
                                button { class: "chipbtn",
                                    onclick: move |_| {
                                        let open = !*fs_chat_open.read();
                                        fs_chat_open.set(open);
                                    },
                                    "💬"
                                    if unread > 0 {
                                        " ({unread})"
                                    }
                                }
                            }
                        }
                    }
                    div { class: "ovl-mid",
                        button { class: "seekbtn",
                            onclick: move |_| {
                                controls.write().on_interact(runtime::now_ms());
                                send(UiCommand::SeekBy(-10_000));
                            },
                            "−10s"
                        }
                        button { class: "play",
                            onclick: move |_| {
                                controls.write().on_interact(runtime::now_ms());
                                if snapshot.shared_playing {
                                    send(UiCommand::Pause);
                                } else {
                                    send(UiCommand::Play);
                                }
                            },
                            if snapshot.shared_playing { "❚❚" } else { "▶" }
                        }
                        button { class: "seekbtn",
                            onclick: move |_| {
                                controls.write().on_interact(runtime::now_ms());
                                send(UiCommand::SeekBy(10_000));
                            },
                            "+10s"
                        }
                    }
                    div { class: "ovl-bot",
                        div { class: "vprog", id: "nana-progress",
                            onclick: move |event| {
                                controls.write().on_interact(runtime::now_ms());
                                let client_x = event.client_coordinates().x;
                                let target_duration = duration;
                                spawn(async move {
                                    let script = format!(
                                        "return (function(){{var r=document.getElementById('nana-progress').getBoundingClientRect(); if(!r.width){{return JSON.stringify({{f:0}});}} return JSON.stringify({{f:({} - r.left)/r.width}});}})()",
                                        client_x
                                    );
                                    if let Ok(value) = document::eval(&script).await {
                                        let text = match value {
                                            serde_json::Value::String(text) => text,
                                            other => other.to_string(),
                                        };
                                        #[derive(serde::Deserialize)]
                                        struct Fraction { f: f64 }
                                        if let Ok(parsed) = serde_json::from_str::<Fraction>(&text) {
                                            let target = (parsed.f.clamp(0.0, 1.0) * target_duration as f64) as i64;
                                            send(UiCommand::SeekTo(target));
                                        }
                                    }
                                });
                            },
                            i { style: "width:{progress_percent}%" }
                        }
                        div { class: "vrow",
                            span { class: "vtime", "{progress_label}" }
                            div { class: "vbtns",
                                button {
                                    class: if *muted.read() { "on" } else { "" },
                                    onclick: move |_| {
                                        controls.write().on_interact(runtime::now_ms());
                                        let next = !*muted.read();
                                        muted.set(next);
                                        if snapshot.current_is_youtube {
                                            send(UiCommand::SetYtMuted(next));
                                        } else {
                                            bridge::player_set_volume(if next { 0.0 } else { *volume.read() as f32 / 100.0 });
                                        }
                                    },
                                    if *muted.read() { "🔇" } else { "🔊" }
                                }
                                button {
                                    onclick: move |_| {
                                        controls.write().on_interact(runtime::now_ms());
                                        let next = !*show_settings.read();
                                        show_settings.set(next);
                                    },
                                    "⚙"
                                }
                                button {
                                    onclick: move |_| {
                                        let next = !*fullscreen.read();
                                        fullscreen.set(next);
                                        bridge::set_fullscreen(next);
                                        if !next {
                                            fs_chat_open.set(false);
                                        }
                                        controls.write().show(runtime::now_ms());
                                    },
                                    if *fullscreen.read() { "⛶ Exit" } else { "⛶" }
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(message) = snapshot.out_of_luck.clone() {
            div { class: "luck",
                b { "{message}" }
                p { "This video can't be embedded. Pick another one." }
                div { class: "row",
                    button { class: "btn",
                        onclick: move |_| state.tab.set(Tab::Library),
                        "Pick another"
                    }
                    button { class: "btn main",
                        onclick: move |_| send(UiCommand::RequestSkip),
                        "Next ⏭"
                    }
                }
            }
        }
        if is_youtube && has_item && snapshot.out_of_luck.is_none() {
            {
                let shared_state = super::yt_shared();
                let failed = shared_state
                    .lock()
                    .map(|guard| matches!(guard.state, nana_client::youtube::PlayerState::Error(0)))
                    .unwrap_or(false);
                if failed {
                    rsx! {
                        div { class: "luck",
                            b { "YouTube player could not load" }
                            p { "Check the connection, then try again." }
                            button { class: "ghostbtn",
                                onclick: move |_| {
                                    yt_retry_at.set(runtime::now_ms());
                                    spawn(async move {
                                        super::yt::retry_init().await;
                                    });
                                },
                                "Try Again"
                            }
                        }
                    }
                } else {
                    rsx! {}
                }
            }
        }
        match snapshot.skip_dialog {
            SkipDialog::WaitingForPartner => rsx! {
                div { class: "banner", "Skip requested · waiting for {snapshot.partner_name}…" }
            },
            SkipDialog::PartnerRequested => rsx! {
                div { class: "dialog",
                    p { "{snapshot.partner_name} wants to skip to the next video." }
                    div { class: "row",
                        button { class: "btn",
                            onclick: move |_| send(UiCommand::DeclineSkip),
                            "Keep watching"
                        }
                        button { class: "btn main",
                            onclick: move |_| send(UiCommand::ApproveSkip),
                            "Skip"
                        }
                    }
                }
            },
            SkipDialog::None => rsx! {},
        }
        if *show_settings.read() && !snapshot.in_pip {
            div { class: "sheet",
                h3 { "Playback settings" }
                div { class: "srow",
                    span { "Speed" }
                    div { class: "chips",
                        for rate in RATES {
                            button {
                                class: if snapshot.shared_rate_milli == rate { "on" } else { "" },
                                onclick: move |_| {
                                    controls.write().on_interact(runtime::now_ms());
                                    send(UiCommand::SetRate(rate));
                                },
                                "{format_rate(rate)}"
                            }
                        }
                    }
                }
                div { class: "srow",
                    span { "Quality" }
                    if is_youtube {
                        div { class: "chips",
                            if snapshot.yt_qualities.is_empty() {
                                span { class: "st", "Auto" }
                            }
                            for quality in snapshot.yt_qualities.clone() {
                                {
                                    let quality_value = quality.clone();
                                    rsx! {
                                        button {
                                            class: if snapshot.yt_current_quality == quality { "on" } else { "" },
                                            onclick: move |_| send(UiCommand::SetYtQuality(quality_value.clone())),
                                            "{quality}"
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        span { class: "st", "Host file" }
                    }
                }
                div { class: "srow",
                    span { "Volume" }
                    input { r#type: "range", min: "0", max: "100",
                        value: "{volume.read()}",
                        oninput: move |event| {
                            if let Ok(value) = event.value().parse::<u32>() {
                                volume.set(value);
                                muted.set(value == 0);
                                if snapshot.current_is_youtube {
                                    send(UiCommand::SetYtVolume(value));
                                    send(UiCommand::SetYtMuted(value == 0));
                                } else {
                                    bridge::player_set_volume(value as f32 / 100.0);
                                }
                            }
                        },
                    }
                    span { class: "st", "{volume.read()}%" }
                }
                div { class: "srow",
                    span { "Brightness" }
                    input { r#type: "range", min: "10", max: "100",
                        value: "{brightness.read()}",
                        oninput: move |event| {
                            if let Ok(value) = event.value().parse::<u32>() {
                                brightness.set(value);
                                bridge::set_brightness(value as f32 / 100.0);
                            }
                        },
                    }
                    span { class: "st", "{brightness.read()}%" }
                }
                div { class: "srow",
                    span { "Loop" }
                    div {
                        class: if snapshot.loop_enabled { "switch on" } else { "switch" },
                        onclick: move |_| send(UiCommand::SetLoop(!snapshot.loop_enabled)),
                        i {}
                    }
                }
                div { class: "row",
                    button { class: "btn",
                        onclick: move |_| {
                            show_settings.set(false);
                            bridge::enter_pip();
                        },
                        "Picture in Picture"
                    }
                    button { class: "btn",
                        onclick: move |_| {
                            controls.write().set_locked(true, runtime::now_ms());
                            show_settings.set(false);
                        },
                        "Lock controls"
                    }
                }
            }
        }
        if !snapshot.in_pip {
            div { class: "react",
                for emote in EMOTES {
                    button {
                        onclick: move |_| send(UiCommand::React(emote.to_string())),
                        "{emote}"
                    }
                }
            }
            ChatPanel { chat_input: chat_input, recording: recording }
        }
        if *fs_chat_open.read() {
            div { class: "fschat",
                div { class: "bar",
                    b { "Chat · {snapshot.partner_name}" }
                    super::widgets::PartnerPresence { online: snapshot.partner_online, name: snapshot.partner_name.clone() }
                }
                p { class: "st", "Floating chat popups pause while this panel is open." }
                p { class: "st", "{progress_label}" }
                ChatPanel { chat_input: chat_input, recording: recording }
                button { class: "bigbtn",
                    onclick: move |_| {
                        fs_chat_open.set(false);
                        danmaku.write().mark_read();
                    },
                    "Back to video"
                }
            }
        }
    }
}

#[component]
fn ChatPanel(chat_input: Signal<String>, recording: Signal<Option<i64>>) -> Element {
    let mut state = app_state();
    let snapshot = state.snap.read().clone();
    let tick = *state.tick.read();
    let _ = tick;
    let now = runtime::now_ms();
    let recording_since = *recording.read();
    let chat_len = snapshot.chat.len();
    use_effect(move || {
        let _ = chat_len;
        spawn(async move {
            let _ = document::eval("return (function(){var el=document.getElementById('nana-chat'); if(el){el.scrollTop=el.scrollHeight;} return 'ok';})()").await;
        });
    });
    rsx! {
        div { class: "chat", id: "nana-chat", style: "max-height:320px",
            if snapshot.chat.is_empty() {
                div { class: "empty", "No messages yet. Say hi!" }
            }
            for row in snapshot.chat.clone() {
                {
                    let row_id = row.id.clone();
                    rsx! {
                        div { class: if row.mine { "bub me" } else { "bub them" }, key: "{row.id}",
                            if let Some(text) = row.text.clone() {
                                "{text}"
                            } else if let Some(duration_ms) = row.voice_duration_ms {
                                button { class: "vn",
                                    onclick: move |_| send(UiCommand::PlayVoice(row_id.clone())),
                                    "▶"
                                    span { class: "wave",
                                        i { style: "height:8px" }
                                        i { style: "height:14px" }
                                        i { style: "height:10px" }
                                        i { style: "height:16px" }
                                        i { style: "height:9px" }
                                    }
                                    "{format_duration_ms(duration_ms as i64)}"
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(started) = recording_since {
            div { class: "banner", "Recording… {format_duration_ms(now - started)} · release to send" }
        }
        div { class: "inputbar",
            button {
                class: if recording_since.is_some() { "micbtn rec" } else { "micbtn" },
                onmousedown: move |_| {
                    bridge::start_recording();
                    recording.set(Some(runtime::now_ms()));
                },
                onmouseup: move |_| {
                    bridge::stop_recording();
                    recording.set(None);
                },
                onmouseleave: move |_| {
                    if recording.read().is_some() {
                        bridge::stop_recording();
                        recording.set(None);
                    }
                },
                ontouchstart: move |_| {
                    bridge::start_recording();
                    recording.set(Some(runtime::now_ms()));
                },
                ontouchend: move |_| {
                    bridge::stop_recording();
                    recording.set(None);
                },
                "🎤"
            }
            input {
                value: "{chat_input.read()}",
                placeholder: "Message {snapshot.partner_name}…",
                oninput: move |event| chat_input.set(event.value()),
                onkeydown: move |event| {
                    if event.key() == Key::Enter {
                        let text = chat_input.read().trim().to_string();
                        if !text.is_empty() {
                            send(UiCommand::SendChat(text));
                            chat_input.set(String::new());
                        }
                    }
                },
            }
            button { class: "sendbtn",
                onclick: move |_| {
                    let text = chat_input.read().trim().to_string();
                    if !text.is_empty() {
                        send(UiCommand::SendChat(text));
                        chat_input.set(String::new());
                    }
                },
                "➤"
            }
        }
    }
}
