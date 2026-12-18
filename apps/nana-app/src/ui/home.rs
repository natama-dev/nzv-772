use super::{app_state, send, Tab};
use crate::logic::format::{format_duration_ms, format_progress};
use crate::runtime::UiCommand;
use dioxus::prelude::*;

#[component]
pub fn HomeScreen() -> Element {
    let mut state = app_state();
    let snapshot = state.snap.read().clone();
    let partner_status = if snapshot.partner_online {
        "App open · ready to watch"
    } else {
        "App closed · invite will wait"
    };
    let progress_percent = match snapshot.current_duration_ms {
        Some(duration) if duration > 0 => {
            (snapshot.shared_position_ms as f64 / duration as f64 * 100.0).clamp(0.0, 100.0)
        }
        _ => 0.0,
    };
    rsx! {
        div { class: "bar",
            b { "Nana Imut" }
            super::widgets::PartnerPresence { online: snapshot.partner_online, name: snapshot.partner_name.clone() }
        }
        div { class: "who",
            super::widgets::Avatar { name: snapshot.partner_name.clone(), avatar: snapshot.partner_avatar.clone(), partner: true, big: false }
            div {
                div { class: "nm", "{snapshot.partner_name}" }
                div { class: "st", "{partner_status}" }
                if !snapshot.partner_username.is_empty() {
                    div { class: "st", "@{snapshot.partner_username}" }
                }
            }
        }
        if snapshot.invited && !snapshot.in_session {
            div { class: "dialog",
                p { "{snapshot.partner_name} invited you to watch" }
                button { class: "bigbtn",
                    onclick: move |_| {
                        send(UiCommand::JoinSession);
                        state.tab.set(Tab::Watch);
                    },
                    "Join Watch Room"
                }
            }
        }
        if snapshot.in_session {
            div { class: "cont",
                h3 { "Session active" }
                div { class: "nm", if snapshot.current_title.is_empty() { "Pick something to watch" } else { "{snapshot.current_title}" } }
                div { class: "st", "{format_progress(snapshot.shared_position_ms, snapshot.current_duration_ms)}" }
                div { class: "prog", i { style: "width:{progress_percent}%" } }
                button { class: "bigbtn",
                    onclick: move |_| state.tab.set(Tab::Watch),
                    "Back to Watch Room"
                }
                button { class: "ghostbtn danger",
                    onclick: move |_| send(UiCommand::EndSession),
                    "End Session"
                }
            }
        } else {
            button { class: "bigbtn",
                onclick: move |_| {
                    send(UiCommand::StartSession);
                    state.tab.set(Tab::Watch);
                },
                "Start Session"
            }
            p { class: "st", style: "text-align:center", "Your partner gets an invite to join." }
        }
        if !snapshot.resume.is_empty() {
            div { class: "cont",
                h3 { "Continue Watching" }
                for item in snapshot.resume.clone() {
                    {
                        let item_id = item.item_id.clone();
                        let percent = match item.duration_ms {
                            Some(duration) if duration > 0 => (item.position_ms as f64 / duration as f64 * 100.0).clamp(0.0, 100.0),
                            _ => 0.0,
                        };
                        rsx! {
                            div { class: "qitem", key: "{item.item_id}",
                                div { class: "qmain",
                                    div { class: "qtitle", "{item.title}" }
                                    div { class: "who2", "{format_progress(item.position_ms, item.duration_ms)} · resumes where you left off" }
                                    div { class: "prog", i { style: "width:{percent}%" } }
                                }
                                button { class: "mini",
                                    onclick: move |_| {
                                        if !snapshot.in_session {
                                            send(UiCommand::StartSession);
                                        }
                                        send(UiCommand::SetItem(item_id.clone()));
                                        state.tab.set(Tab::Watch);
                                    },
                                    "▶"
                                }
                            }
                        }
                    }
                }
            }
        }
        div { class: "row",
            button { class: "btn",
                onclick: move |_| {
                    send(UiCommand::FetchLibrary);
                    state.tab.set(Tab::Library);
                },
                "Local Library"
            }
            button { class: "btn",
                onclick: move |_| state.tab.set(Tab::Library),
                "YouTube"
            }
            button { class: "btn",
                onclick: move |_| state.tab.set(Tab::Watch),
                "Chat"
            }
        }
        if !snapshot.has_group {
            div { class: "banner", "Encryption group is still forming. Keep both apps open for a moment." }
        }
        p { class: "st", style: "text-align:center;margin-top:14px",
            "Queue: {snapshot.queue.len()} item(s)"
            if let Some(duration) = snapshot.current_duration_ms {
                " · Now: {format_duration_ms(duration)}"
            }
        }
    }
}
