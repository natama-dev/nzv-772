use super::{app_state, send, Tab};
use crate::logic::format::format_duration_ms;
use crate::runtime::UiCommand;
use dioxus::prelude::*;

#[component]
pub fn QueueScreen() -> Element {
    let mut state = app_state();
    let snapshot = state.snap.read().clone();
    let queue = snapshot.queue.clone();
    let current_id = snapshot.current_item_id.clone();
    rsx! {
        div { class: "bar",
            b { "Queue" }
            span { "{queue.len()} item(s)" }
        }
        div { class: "row",
            button { class: "btn",
                onclick: move |_| {
                    send(UiCommand::FetchLibrary);
                    state.tab.set(Tab::Library);
                },
                "+ Local File"
            }
            button { class: "btn",
                onclick: move |_| state.tab.set(Tab::Library),
                "+ YouTube"
            }
        }
        div { class: "queue",
            h3 { "Up Next" }
            if queue.is_empty() {
                div { class: "empty", "Queue is empty" }
            }
            for (index, item) in queue.iter().enumerate() {
                {
                    let item_id = item.item_id.clone();
                    let remove_id = item.item_id.clone();
                    let up_id = item.item_id.clone();
                    let down_id = item.item_id.clone();
                    let is_current = current_id.as_deref() == Some(item.item_id.as_str());
                    let added_by = if item.added_by_me { "You" } else { snapshot.partner_name.as_str() };
                    let duration_text = item.duration_ms.map(format_duration_ms).unwrap_or_default();
                    rsx! {
                        div { class: "qitem", key: "{item.item_id}",
                            div { class: "thumb",
                                if let Some(src) = item.thumbnail.clone() {
                                    img { src: "{src}", alt: "{item.title}" }
                                } else if item.is_youtube {
                                    "▶"
                                } else {
                                    "🎬"
                                }
                            }
                            div { class: "qmain",
                                div { class: "qtitle",
                                    "{item.title}"
                                    if is_current {
                                        span { class: "badge mint", "Now playing" }
                                    }
                                    if item.is_youtube {
                                        span { class: "badge", "YouTube" }
                                    }
                                    if item.is_youtube && !item.embeddable {
                                        span { class: "badge red", "Can't embed" }
                                    }
                                }
                                div { class: "who2", "added by {added_by} · {duration_text}" }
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
                            button { class: "mini",
                                disabled: index == 0,
                                onclick: move |_| send(UiCommand::MoveQueue(up_id.clone(), index - 1)),
                                "↑"
                            }
                            button { class: "mini",
                                disabled: index + 1 >= queue.len(),
                                onclick: move |_| send(UiCommand::MoveQueue(down_id.clone(), index + 1)),
                                "↓"
                            }
                            button { class: "x",
                                onclick: move |_| send(UiCommand::RemoveQueue(remove_id.clone())),
                                "✕"
                            }
                        }
                    }
                }
            }
        }
        p { class: "st", style: "text-align:center;margin-top:12px", "Tap ▶ to play an item now. Skip needs both partners to agree." }
    }
}
