use dioxus::prelude::*;
use nana_host::{
    runtime::{RuntimeError, TunnelState},
    strings::STRINGS_DE,
};
use std::{path::PathBuf, sync::Arc};

use crate::{
    controller::{ControllerStatus, HostController},
    view::{account_line, duration_line, pairing_line, status_lines, version_line},
};

const PAGE_STYLE: &str = "min-height:100vh;background:#1d1430;color:#f5efff;font-family:system-ui,sans-serif;padding:16px;box-sizing:border-box;";
const CARD_STYLE: &str = "background:#2a1e47;border:1px solid #4a3577;border-radius:14px;padding:14px;margin-bottom:12px;";
const TITLE_STYLE: &str = "font-size:22px;font-weight:700;margin:0;";
const SUB_STYLE: &str = "color:#cdbcf5;font-size:13px;margin:4px 0 0 0;";
const HEAD_STYLE: &str = "font-size:16px;font-weight:700;margin:0 0 10px 0;";
const ROW_STYLE: &str = "display:flex;justify-content:space-between;gap:12px;padding:6px 0;border-bottom:1px solid #3d2c63;";
const LABEL_STYLE: &str = "color:#cdbcf5;font-size:14px;";
const VALUE_STYLE: &str = "font-size:14px;font-weight:600;text-align:right;";
const BTN_STYLE: &str = "background:#ff5fa2;color:#ffffff;border:none;border-radius:10px;padding:10px 14px;font-size:15px;font-weight:700;cursor:pointer;width:100%;margin-top:10px;";
const BTN_ALT_STYLE: &str = "background:#4a3577;color:#f5efff;border:none;border-radius:10px;padding:10px 14px;font-size:15px;font-weight:600;cursor:pointer;width:100%;margin-top:8px;";
const INPUT_STYLE: &str = "width:100%;box-sizing:border-box;background:#1d1430;color:#f5efff;border:1px solid #4a3577;border-radius:10px;padding:10px;font-size:15px;margin-top:6px;";
const CODE_STYLE: &str = "font-size:34px;font-weight:800;letter-spacing:6px;text-align:center;padding:10px 0;";
const MSG_STYLE: &str = "background:#3d2c63;border:1px solid #ff5fa2;border-radius:10px;padding:10px;margin-bottom:12px;font-size:14px;";
const WARN_STYLE: &str = "color:#ffb3cd;font-size:14px;margin-top:8px;";
const NOTE_STYLE: &str = "color:#cdbcf5;font-size:13px;margin-top:8px;";
const THUMB_STYLE: &str = "width:96px;height:54px;object-fit:cover;border-radius:8px;background:#1d1430;";
const ITEM_STYLE: &str = "display:flex;gap:12px;align-items:center;padding:8px 0;border-bottom:1px solid #3d2c63;";
const ITEM_TEXT_STYLE: &str = "flex:1;min-width:0;";
const ITEM_TITLE_STYLE: &str = "font-size:15px;font-weight:600;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;";
const CHECK_ROW_STYLE: &str = "display:flex;gap:8px;align-items:center;margin-top:10px;font-size:14px;";

#[derive(Debug, Clone, PartialEq, Eq)]
struct LibraryItem {
    file_id: String,
    title: String,
    duration: String,
    thumb: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingVideo {
    path: PathBuf,
    name: String,
    thumb: Option<String>,
    picked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickKind {
    Video,
    Firebase,
}

#[component]
pub fn App() -> Element {
    let controller = use_hook(|| HostController::open_default().ok().map(Arc::new));
    let controller = match controller {
        Some(controller) => controller,
        None => {
            return rsx! {
                div { style: PAGE_STYLE,
                    div { style: CARD_STYLE, "{STRINGS_DE.error_generic}" }
                }
            };
        }
    };

    let mut status = use_signal(|| None::<ControllerStatus>);
    let mut library = use_signal(Vec::<LibraryItem>::new);
    let mut pairing_code = use_signal(|| None::<String>);
    let mut reset_info = use_signal(|| None::<(String, String)>);
    let mut token_input = use_signal(String::new);
    let mut youtube_input = use_signal(String::new);
    let mut message = use_signal(|| None::<String>);
    let mut guard_blocked = use_signal(|| false);
    let mut override_guard = use_signal(|| false);
    let mut pending = use_signal(|| None::<PendingVideo>);
    let mut pick_kind = use_signal(|| PickKind::Video);
    let mut busy = use_signal(|| false);

    #[cfg(windows)]
    {
        let tray_controller = Arc::clone(&controller);
        let tray_ids = use_hook(|| {
            use dioxus::desktop::trayicon::menu::{Menu, MenuItem};
            let open_item = MenuItem::with_id("open", STRINGS_DE.tray_open, true, None);
            let start_item = MenuItem::with_id("start", STRINGS_DE.server_start, true, None);
            let stop_item = MenuItem::with_id("stop", STRINGS_DE.server_stop, true, None);
            let quit_item = MenuItem::with_id("quit", STRINGS_DE.tray_quit, true, None);
            let ids = (
                open_item.id().clone(),
                start_item.id().clone(),
                stop_item.id().clone(),
                quit_item.id().clone(),
            );
            let menu = Menu::new();
            let _ = menu.append(&open_item);
            let _ = menu.append(&start_item);
            let _ = menu.append(&stop_item);
            let _ = menu.append(&quit_item);
            dioxus::desktop::trayicon::init_tray_icon(menu, None);
            ids
        });
        let window = dioxus::desktop::use_window();
        dioxus::desktop::use_tray_menu_event_handler(move |event| {
            let (open_id, start_id, stop_id, quit_id) = &tray_ids;
            if &event.id == open_id {
                window.set_visible(true);
                window.set_focus();
            } else if &event.id == start_id {
                let controller = Arc::clone(&tray_controller);
                spawn(async move {
                    let _ = controller.start(false).await;
                });
            } else if &event.id == stop_id {
                let controller = Arc::clone(&tray_controller);
                spawn(async move {
                    controller.stop().await;
                });
            } else if &event.id == quit_id {
                let controller = Arc::clone(&tray_controller);
                let window = window.clone();
                spawn(async move {
                    controller.stop().await;
                    window.set_close_behavior(
                        dioxus::desktop::WindowCloseBehaviour::WindowCloses,
                    );
                    window.close();
                });
            }
        });
    }

    {
        let poll_controller = Arc::clone(&controller);
        use_future(move || {
            let controller = Arc::clone(&poll_controller);
            async move {
                loop {
                    let next_status = controller.status();
                    if next_status.host.pairing_remaining_secs.is_none() {
                        pairing_code.set(None);
                    }
                    let entries = controller.library_entries();
                    let current_ids: Vec<String> =
                        entries.iter().map(|item| item.entry.file_id.clone()).collect();
                    let known_ids: Vec<String> =
                        library.read().iter().map(|item| item.file_id.clone()).collect();
                    if current_ids != known_ids {
                        let items = entries
                            .into_iter()
                            .map(|item| LibraryItem {
                                thumb: controller.thumbnail_data_uri(&item.entry.file_id),
                                duration: duration_line(item.entry.duration_ms),
                                title: item.entry.title.clone(),
                                file_id: item.entry.file_id.clone(),
                            })
                            .collect::<Vec<_>>();
                        library.set(items);
                    }
                    status.set(Some(next_status));
                    let pending_empty = pending.read().is_none();
                    if pending_empty {
                        if let Some(path) = controller.take_picked_path() {
                            match *pick_kind.read() {
                                PickKind::Video => {
                                    let name = path
                                        .file_name()
                                        .map(|value| value.to_string_lossy().to_string())
                                        .unwrap_or_default();
                                    let thumb = controller.pending_thumbnail_data_uri(&path);
                                    pending.set(Some(PendingVideo {
                                        path,
                                        name,
                                        thumb,
                                        picked: true,
                                    }));
                                }
                                PickKind::Firebase => {
                                    let ok = std::fs::read_to_string(&path)
                                        .map(|json| controller.import_firebase(&json))
                                        .unwrap_or(false);
                                    message.set(Some(
                                        if ok {
                                            STRINGS_DE.saved
                                        } else {
                                            STRINGS_DE.firebase_invalid
                                        }
                                        .to_string(),
                                    ));
                                }
                            }
                        }
                    }
                    controller.sleep_ms(2_000).await;
                }
            }
        });
    }

    let status_snapshot = status.read().clone();
    let lines = status_snapshot
        .as_ref()
        .map(|value| status_lines(&value.host, &value.runtime));
    let running = status_snapshot
        .as_ref()
        .map(|value| value.runtime.running)
        .unwrap_or(false);
    let guard_warning = status_snapshot
        .as_ref()
        .map(|value| value.runtime.guard_warning)
        .unwrap_or(false);
    let pairing_text = status_snapshot
        .as_ref()
        .map(|value| pairing_line(&value.host))
        .unwrap_or_else(|| STRINGS_DE.pairing_none.to_string());
    let version_text = status_snapshot
        .as_ref()
        .map(|value| version_line(&value.host))
        .unwrap_or_default();
    let accounts = status_snapshot
        .as_ref()
        .map(|value| value.host.accounts.clone())
        .unwrap_or_default();
    let youtube_ok = status_snapshot
        .as_ref()
        .map(|value| value.host.youtube_configured)
        .unwrap_or(false);
    let firebase_ok = status_snapshot
        .as_ref()
        .map(|value| value.host.fcm_configured)
        .unwrap_or(false);
    let battery_ok = status_snapshot
        .as_ref()
        .and_then(|value| value.battery_ok);
    let tunnel_state = status_snapshot
        .as_ref()
        .map(|value| value.runtime.tunnel)
        .unwrap_or(TunnelState::NotStarted);

    let start_controller = Arc::clone(&controller);
    let stop_controller = Arc::clone(&controller);
    let pairing_controller = Arc::clone(&controller);
    let token_controller = Arc::clone(&controller);
    let youtube_controller = Arc::clone(&controller);
    let firebase_controller = Arc::clone(&controller);
    let firebase_clear_controller = Arc::clone(&controller);
    let add_controller = Arc::clone(&controller);
    let rescan_controller = Arc::clone(&controller);
    let pending_controller = Arc::clone(&controller);
    let battery_controller = Arc::clone(&controller);

    rsx! {
        div { style: PAGE_STYLE,
            div { style: CARD_STYLE,
                h1 { style: TITLE_STYLE, "{STRINGS_DE.app_title}" }
                p { style: SUB_STYLE, "{version_text}" }
            }
            if let Some(text) = message.read().clone() {
                div { style: MSG_STYLE, "{text}" }
            }
            div { style: CARD_STYLE,
                h2 { style: HEAD_STYLE, "{STRINGS_DE.status_server}" }
                if let Some(lines) = lines.clone() {
                    div { style: ROW_STYLE,
                        span { style: LABEL_STYLE, "{STRINGS_DE.status_server}" }
                        span { style: VALUE_STYLE, "{lines.server}" }
                    }
                    div { style: ROW_STYLE,
                        span { style: LABEL_STYLE, "{STRINGS_DE.status_tunnel}" }
                        span { style: VALUE_STYLE, "{lines.tunnel}" }
                    }
                    div { style: ROW_STYLE,
                        span { style: LABEL_STYLE, "{STRINGS_DE.status_folder}" }
                        span { style: VALUE_STYLE, "{lines.folder}" }
                    }
                    div { style: ROW_STYLE,
                        span { style: LABEL_STYLE, "{STRINGS_DE.status_devices}" }
                        span { style: VALUE_STYLE, "{lines.devices}" }
                    }
                    div { style: ROW_STYLE,
                        span { style: LABEL_STYLE, "{STRINGS_DE.status_accounts}" }
                        span { style: VALUE_STYLE, "{lines.accounts}" }
                    }
                    div { style: ROW_STYLE,
                        span { style: LABEL_STYLE, "{STRINGS_DE.status_session}" }
                        span { style: VALUE_STYLE, "{lines.session}" }
                    }
                    div { style: ROW_STYLE,
                        span { style: LABEL_STYLE, "{STRINGS_DE.update_label}" }
                        span { style: VALUE_STYLE, "{lines.updates}" }
                    }
                }
                if guard_warning || *guard_blocked.read() {
                    p { style: WARN_STYLE, "{STRINGS_DE.guard_warning}" }
                    label { style: CHECK_ROW_STYLE,
                        input {
                            r#type: "checkbox",
                            checked: *override_guard.read(),
                            onchange: move |event| override_guard.set(event.checked()),
                        }
                        "{STRINGS_DE.guard_override}"
                    }
                }
                if running {
                    button {
                        style: BTN_STYLE,
                        disabled: *busy.read(),
                        onclick: move |_| {
                            let controller = Arc::clone(&stop_controller);
                            busy.set(true);
                            spawn(async move {
                                controller.stop().await;
                                busy.set(false);
                            });
                        },
                        "{STRINGS_DE.server_stop}"
                    }
                } else {
                    button {
                        style: BTN_STYLE,
                        disabled: *busy.read(),
                        onclick: move |_| {
                            let controller = Arc::clone(&start_controller);
                            let override_value = *override_guard.read();
                            busy.set(true);
                            spawn(async move {
                                match controller.start(override_value).await {
                                    Ok(_) => {
                                        guard_blocked.set(false);
                                        message.set(None);
                                    }
                                    Err(RuntimeError::OtherHostRunning) => {
                                        guard_blocked.set(true);
                                        message.set(Some(STRINGS_DE.guard_refused.to_string()));
                                    }
                                    Err(_) => {
                                        message.set(Some(STRINGS_DE.start_failed.to_string()));
                                    }
                                }
                                busy.set(false);
                            });
                        },
                        "{STRINGS_DE.server_start}"
                    }
                }
                p { style: NOTE_STYLE, "{STRINGS_DE.idle_note}" }
            }
            div { style: CARD_STYLE,
                h2 { style: HEAD_STYLE, "{STRINGS_DE.pairing_code}" }
                if let Some(code) = pairing_code.read().clone() {
                    div { style: CODE_STYLE, "{code}" }
                    p { style: NOTE_STYLE, "{pairing_text}" }
                } else {
                    p { style: NOTE_STYLE, "{STRINGS_DE.pairing_none}" }
                }
                button {
                    style: BTN_ALT_STYLE,
                    onclick: move |_| {
                        let controller = Arc::clone(&pairing_controller);
                        match controller.new_pairing_code() {
                            Some(code) => pairing_code.set(Some(code)),
                            None => message.set(Some(STRINGS_DE.error_generic.to_string())),
                        }
                    },
                    "{STRINGS_DE.pairing_new}"
                }
                p { style: NOTE_STYLE, "{STRINGS_DE.pairing_hint}" }
            }
            div { style: CARD_STYLE,
                h2 { style: HEAD_STYLE, "{STRINGS_DE.status_accounts}" }
                if accounts.is_empty() {
                    p { style: NOTE_STYLE, "{STRINGS_DE.accounts_none}" }
                }
                for account in accounts.iter() {
                    {
                        let username = account.username.clone();
                        let reset_controller = Arc::clone(&controller);
                        rsx! {
                            div { style: ITEM_STYLE,
                                div { style: ITEM_TEXT_STYLE,
                                    div { style: ITEM_TITLE_STYLE, "{account_line(account)}" }
                                }
                                button {
                                    style: BTN_ALT_STYLE,
                                    onclick: move |_| {
                                        match reset_controller.reset_password(&username) {
                                            Some(code) => {
                                                reset_info.set(Some((username.clone(), code)));
                                            }
                                            None => {
                                                message.set(Some(STRINGS_DE.error_generic.to_string()));
                                            }
                                        }
                                    },
                                    "{STRINGS_DE.password_reset}"
                                }
                            }
                        }
                    }
                }
                if let Some((username, code)) = reset_info.read().clone() {
                    p { style: NOTE_STYLE, "{STRINGS_DE.password_reset_for} {username}" }
                    div { style: CODE_STYLE, "{code}" }
                    p { style: NOTE_STYLE, "{STRINGS_DE.password_reset_code}" }
                }
            }
            div { style: CARD_STYLE,
                h2 { style: HEAD_STYLE, "{STRINGS_DE.library_videos}" }
                button {
                    style: BTN_STYLE,
                    onclick: move |_| {
                        let controller = Arc::clone(&add_controller);
                        #[cfg(windows)]
                        {
                            spawn(async move {
                                let picked = rfd::AsyncFileDialog::new()
                                    .add_filter(
                                        STRINGS_DE.library_videos,
                                        &[
                                            "mp4", "mkv", "webm", "mov", "avi", "m4v", "ts",
                                            "wmv", "flv", "mpg", "mpeg", "3gp",
                                        ],
                                    )
                                    .pick_file()
                                    .await;
                                if let Some(handle) = picked {
                                    let path = handle.path().to_path_buf();
                                    let name = path
                                        .file_name()
                                        .map(|value| value.to_string_lossy().to_string())
                                        .unwrap_or_default();
                                    let thumb = controller.pending_thumbnail_data_uri(&path);
                                    pending.set(Some(PendingVideo {
                                        path,
                                        name,
                                        thumb,
                                        picked: false,
                                    }));
                                }
                            });
                        }
                        #[cfg(target_os = "android")]
                        {
                            pick_kind.set(PickKind::Video);
                            controller.pick_document("video/*");
                        }
                    },
                    "{STRINGS_DE.video_add}"
                }
                if let Some(item) = pending.read().clone() {
                    div { style: ITEM_STYLE,
                        if let Some(thumb) = item.thumb.clone() {
                            img { style: THUMB_STYLE, src: "{thumb}" }
                        } else {
                            div { style: THUMB_STYLE, "{STRINGS_DE.thumbnail_missing}" }
                        }
                        div { style: ITEM_TEXT_STYLE,
                            div { style: ITEM_TITLE_STYLE, "{item.name}" }
                            div { style: NOTE_STYLE, "{STRINGS_DE.video_choose_action}" }
                        }
                    }
                    button {
                        style: BTN_STYLE,
                        onclick: {
                            let item = item.clone();
                            let controller = Arc::clone(&pending_controller);
                            move |_| {
                                let added = if item.picked {
                                    controller.add_picked_video(&item.path, true)
                                } else {
                                    controller.add_video(&item.path, true)
                                };
                                pending.set(None);
                                message.set(Some(
                                    if added.is_some() {
                                        STRINGS_DE.video_added
                                    } else {
                                        STRINGS_DE.video_add_failed
                                    }
                                    .to_string(),
                                ));
                            }
                        },
                        "{STRINGS_DE.video_move}"
                    }
                    button {
                        style: BTN_ALT_STYLE,
                        onclick: {
                            let item = item.clone();
                            let controller = Arc::clone(&pending_controller);
                            move |_| {
                                let added = if item.picked {
                                    controller.add_picked_video(&item.path, false)
                                } else {
                                    controller.add_video(&item.path, false)
                                };
                                pending.set(None);
                                message.set(Some(
                                    if added.is_some() {
                                        STRINGS_DE.video_added
                                    } else {
                                        STRINGS_DE.video_add_failed
                                    }
                                    .to_string(),
                                ));
                            }
                        },
                        "{STRINGS_DE.video_copy}"
                    }
                    button {
                        style: BTN_ALT_STYLE,
                        onclick: move |_| pending.set(None),
                        "{STRINGS_DE.cancel}"
                    }
                }
                if library.read().is_empty() {
                    p { style: NOTE_STYLE, "{STRINGS_DE.video_list_empty}" }
                }
                for item in library.read().iter() {
                    div { style: ITEM_STYLE,
                        if let Some(thumb) = item.thumb.clone() {
                            img { style: THUMB_STYLE, src: "{thumb}" }
                        } else {
                            div { style: THUMB_STYLE, "{STRINGS_DE.thumbnail_missing}" }
                        }
                        div { style: ITEM_TEXT_STYLE,
                            div { style: ITEM_TITLE_STYLE, "{item.title}" }
                            div { style: NOTE_STYLE, "{item.duration}" }
                        }
                    }
                }
                button {
                    style: BTN_ALT_STYLE,
                    onclick: move |_| {
                        rescan_controller.rescan();
                        library.set(Vec::new());
                    },
                    "{STRINGS_DE.library_rescan}"
                }
            }
            div { style: CARD_STYLE,
                h2 { style: HEAD_STYLE, "{STRINGS_DE.settings}" }
                p { style: LABEL_STYLE, "{STRINGS_DE.tunnel_token_label}" }
                input {
                    style: INPUT_STYLE,
                    r#type: "password",
                    value: "{token_input}",
                    placeholder: STRINGS_DE.tunnel_token_hint,
                    oninput: move |event| token_input.set(event.value()),
                }
                button {
                    style: BTN_STYLE,
                    disabled: *busy.read(),
                    onclick: move |_| {
                        let controller = Arc::clone(&token_controller);
                        let token = token_input.read().clone();
                        busy.set(true);
                        spawn(async move {
                            match controller.connect_tunnel(&token).await {
                                Ok(()) => {
                                    token_input.set(String::new());
                                    message.set(Some(STRINGS_DE.token_saved.to_string()));
                                }
                                Err(_) => {
                                    message.set(Some(STRINGS_DE.token_invalid.to_string()));
                                }
                            }
                            busy.set(false);
                        });
                    },
                    "{STRINGS_DE.tunnel_connect}"
                }
                p { style: NOTE_STYLE,
                    if tunnel_state == TunnelState::Running {
                        "{STRINGS_DE.tunnel_connected}"
                    } else if tunnel_state == TunnelState::NotConfigured {
                        "{STRINGS_DE.tunnel_not_configured}"
                    } else {
                        "{STRINGS_DE.tunnel_disconnected}"
                    }
                }
                p { style: LABEL_STYLE, "{STRINGS_DE.youtube_key_label}" }
                input {
                    style: INPUT_STYLE,
                    r#type: "password",
                    value: "{youtube_input}",
                    placeholder: STRINGS_DE.youtube_key_hint,
                    oninput: move |event| youtube_input.set(event.value()),
                }
                button {
                    style: BTN_ALT_STYLE,
                    onclick: move |_| {
                        let key = youtube_input.read().clone();
                        if youtube_controller.set_youtube_key(&key) {
                            youtube_input.set(String::new());
                            message.set(Some(STRINGS_DE.saved.to_string()));
                        } else {
                            message.set(Some(STRINGS_DE.error_generic.to_string()));
                        }
                    },
                    "{STRINGS_DE.youtube_key_save}"
                }
                p { style: NOTE_STYLE,
                    if youtube_ok {
                        "{STRINGS_DE.youtube_configured}"
                    } else {
                        "{STRINGS_DE.youtube_missing}"
                    }
                }
                p { style: LABEL_STYLE, "{STRINGS_DE.firebase_label}" }
                button {
                    style: BTN_ALT_STYLE,
                    onclick: move |_| {
                        let controller = Arc::clone(&firebase_controller);
                        #[cfg(windows)]
                        {
                            spawn(async move {
                                let picked = rfd::AsyncFileDialog::new()
                                    .add_filter("JSON", &["json"])
                                    .pick_file()
                                    .await;
                                if let Some(handle) = picked {
                                    let ok = std::fs::read_to_string(handle.path())
                                        .map(|json| controller.import_firebase(&json))
                                        .unwrap_or(false);
                                    message.set(Some(
                                        if ok {
                                            STRINGS_DE.saved
                                        } else {
                                            STRINGS_DE.firebase_invalid
                                        }
                                        .to_string(),
                                    ));
                                }
                            });
                        }
                        #[cfg(target_os = "android")]
                        {
                            pick_kind.set(PickKind::Firebase);
                            controller.pick_document("application/json");
                        }
                    },
                    "{STRINGS_DE.firebase_import}"
                }
                if firebase_ok {
                    button {
                        style: BTN_ALT_STYLE,
                        onclick: move |_| {
                            firebase_clear_controller.clear_firebase();
                            message.set(Some(STRINGS_DE.saved.to_string()));
                        },
                        "{STRINGS_DE.firebase_remove}"
                    }
                }
                p { style: NOTE_STYLE,
                    if firebase_ok {
                        "{STRINGS_DE.firebase_configured}"
                    } else {
                        "{STRINGS_DE.firebase_missing}"
                    }
                }
                if let Some(ok) = battery_ok {
                    p { style: LABEL_STYLE, "{STRINGS_DE.battery_label}" }
                    p { style: NOTE_STYLE,
                        if ok {
                            "{STRINGS_DE.battery_ok}"
                        } else {
                            "{STRINGS_DE.battery_missing}"
                        }
                    }
                    if !ok {
                        button {
                            style: BTN_ALT_STYLE,
                            onclick: move |_| battery_controller.request_battery_exemption(),
                            "{STRINGS_DE.battery_request}"
                        }
                    }
                }
            }
        }
    }
}
