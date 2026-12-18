use super::{app_state, send};
use crate::bridge;
use crate::logbuf;
use crate::logic::diagnostics::{diagnostic_lines, export_log_text, DiagnosticsInput};
use crate::logic::format::format_bytes;
use crate::runtime::{self, UiCommand};
use dioxus::prelude::*;
use nana_core::PROTOCOL_VERSION;

#[component]
pub fn SettingsScreen() -> Element {
    let mut state = app_state();
    let snapshot = state.snap.read().clone();
    let input = DiagnosticsInput {
        server: snapshot.server.clone(),
        connection: snapshot.connection_test.clone(),
        has_group: snapshot.has_group,
        paired: snapshot.paired,
        protocol_version: PROTOCOL_VERSION,
        app_version: runtime::APP_VERSION.to_string(),
        outbox_len: snapshot.outbox_len,
        cache_bytes: snapshot.cache_bytes,
    };
    let lines = diagnostic_lines(&input);
    let mut update_note = use_signal(|| false);
    rsx! {
        div { class: "bar",
            b { "Settings" }
            button { class: "mini",
                onclick: move |_| state.settings_open.set(false),
                "Done"
            }
        }
        super::pin::ServerChangePanel { require_password: true, on_done: move |_| {} }
        div { class: "sheet",
            h3 { "Notifications" }
            div { class: "srow",
                span { "Push notifications" }
                div {
                    class: if snapshot.push_enabled { "switch on" } else { "switch" },
                    onclick: move |_| {
                        let next = !snapshot.push_enabled;
                        send(UiCommand::SetPushEnabled(next));
                        if next {
                            bridge::request_notification_permission();
                        }
                    },
                    i {}
                }
            }
            p { class: "st", "Chat and session invites while the app is closed. Push wakes the app to sync; message content never travels through push." }
        }
        div { class: "sheet",
            h3 { "Storage" }
            div { class: "srow",
                span { "Media cache" }
                span { class: "st", "{format_bytes(snapshot.cache_bytes)}" }
            }
            button { class: "ghostbtn",
                onclick: move |_| send(UiCommand::ClearCache),
                "Clear cache"
            }
        }
        div { class: "sheet",
            h3 { "Diagnostics" }
            for line in lines {
                div { class: "srow",
                    span { "{line.label}" }
                    span { class: "st", "{line.value}" }
                }
            }
            button { class: "ghostbtn",
                onclick: move |_| send(UiCommand::ForceResync),
                "Force resync"
            }
            button { class: "ghostbtn",
                onclick: move |_| {
                    let text = export_log_text(&logbuf::lines(), &input);
                    bridge::share_text("Nana Imut diagnostics", &text);
                },
                "Export logs"
            }
        }
        div { class: "sheet",
            h3 { "App" }
            div { class: "srow",
                span { "Version" }
                span { class: "st", "{runtime::APP_VERSION}" }
            }
            button { class: "ghostbtn",
                onclick: move |_| update_note.set(true),
                "Check for updates"
            }
            if *update_note.read() {
                p { class: "st", "Updates are installed manually. Ask Nana Host for the newest Nana Imut APK, then install it over this app." }
            }
        }
    }
}
