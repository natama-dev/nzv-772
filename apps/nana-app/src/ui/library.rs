use super::{app_state, send, Tab};
use crate::logic::format::format_duration_ms;
use crate::runtime::UiCommand;
use dioxus::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LibraryTab {
    Local,
    Youtube,
}

#[component]
pub fn LibraryScreen() -> Element {
    let mut state = app_state();
    let snapshot = state.snap.read().clone();
    let mut tab = use_signal(|| LibraryTab::Local);
    let mut query = use_signal(String::new);
    let mut link = use_signal(String::new);
    let mut pending_watch = use_signal(|| None::<String>);
    let pending_title = pending_watch.read().clone();
    if let Some(title) = pending_title {
        if let Some(item) = snapshot.queue.iter().find(|item| item.title == title) {
            let item_id = item.item_id.clone();
            pending_watch.set(None);
            if !snapshot.in_session {
                send(UiCommand::StartSession);
            }
            send(UiCommand::SetItem(item_id));
            state.tab.set(Tab::Watch);
        }
    }
    rsx! {
        div { class: "bar",
            b { "Library" }
            span { if snapshot.host_offline { "Host offline" } else { "Host connected" } }
        }
        div { class: "seg",
            button {
                class: if *tab.read() == LibraryTab::Local { "on" } else { "" },
                onclick: move |_| tab.set(LibraryTab::Local),
                "Local Library"
            }
            button {
                class: if *tab.read() == LibraryTab::Youtube { "on" } else { "" },
                onclick: move |_| tab.set(LibraryTab::Youtube),
                "YouTube"
            }
        }
        match *tab.read() {
            LibraryTab::Local => rsx! {
                div { class: "row",
                    button { class: "btn",
                        disabled: snapshot.library_busy,
                        onclick: move |_| send(UiCommand::FetchLibrary),
                        if snapshot.library_busy { "Loading…" } else { "Refresh" }
                    }
                    button { class: "btn",
                        disabled: snapshot.library_busy,
                        onclick: move |_| send(UiCommand::RescanLibrary),
                        "Rescan host folder"
                    }
                }
                div { class: "queue",
                    h3 { "Host folder /nanaimut" }
                    if snapshot.library.is_empty() {
                        div { class: "empty", "No videos found. Add files to the host folder, then rescan." }
                    }
                    for item in snapshot.library.clone() {
                        {
                            let add_id = item.file_id.clone();
                            let watch_id = item.file_id.clone();
                            let watch_title = item.title.clone();
                            let duration_text = item.duration_ms.map(format_duration_ms).unwrap_or_default();
                            rsx! {
                                div { class: "res", key: "{item.file_id}",
                                    div { class: "thumb",
                                        if let Some(src) = item.thumbnail.clone() {
                                            img { src: "{src}", alt: "{item.title}" }
                                        } else {
                                            "🎬"
                                        }
                                    }
                                    div { class: "qmain",
                                        div { class: "qtitle",
                                            "{item.title}"
                                            if item.needs_transcode {
                                                span { class: "badge gold", "Converts on host" }
                                            }
                                        }
                                        div { class: "dur", "{duration_text}" }
                                    }
                                    button { class: "mini",
                                        onclick: move |_| send(UiCommand::AddLocalToQueue { file_id: add_id.clone() }),
                                        "+ Queue"
                                    }
                                    button { class: "mini",
                                        onclick: move |_| {
                                            pending_watch.set(Some(watch_title.clone()));
                                            send(UiCommand::AddLocalToQueue { file_id: watch_id.clone() });
                                        },
                                        "▶ Watch"
                                    }
                                }
                            }
                        }
                    }
                }
            },
            LibraryTab::Youtube => rsx! {
                div { class: "field",
                    label { "Search YouTube" }
                    input { class: "search",
                        value: "{query.read()}",
                        placeholder: "Search videos…",
                        oninput: move |event| query.set(event.value()),
                        onkeydown: move |event| {
                            if event.key() == Key::Enter {
                                send(UiCommand::YoutubeSearch(query.read().trim().to_string()));
                            }
                        },
                    }
                }
                button { class: "bigbtn",
                    disabled: snapshot.yt_busy,
                    onclick: move |_| send(UiCommand::YoutubeSearch(query.read().trim().to_string())),
                    if snapshot.yt_busy { "Searching…" } else { "Search" }
                }
                div { class: "field",
                    label { "Or paste a YouTube link" }
                    input { class: "search",
                        value: "{link.read()}",
                        placeholder: "https://www.youtube.com/watch?v=…",
                        oninput: move |event| link.set(event.value()),
                    }
                }
                button { class: "ghostbtn",
                    disabled: snapshot.yt_busy,
                    onclick: move |_| {
                        let url = link.read().trim().to_string();
                        if !url.is_empty() {
                            send(UiCommand::ResolveAndAddYoutube { url });
                            link.set(String::new());
                        }
                    },
                    "Add link to queue"
                }
                if let Some(error) = snapshot.yt_error.clone() {
                    div { class: "errbox", "{error}" }
                }
                div { class: "queue",
                    h3 { "Results" }
                    if snapshot.yt_results.is_empty() {
                        div { class: "empty", "Search for something to watch together." }
                    }
                    for item in snapshot.yt_results.clone() {
                        {
                            let add_id = item.video_id.clone();
                            let watch_id = item.video_id.clone();
                            let watch_title = item.title.clone();
                            let duration_text = item.duration_ms.map(format_duration_ms).unwrap_or_default();
                            let playable = item.embeddable && !item.region_blocked;
                            rsx! {
                                div { class: "res", key: "{item.video_id}",
                                    div { class: "thumb",
                                        img { src: "{item.thumbnail_url}", alt: "{item.title}" }
                                    }
                                    div { class: "qmain",
                                        div { class: "qtitle",
                                            "{item.title}"
                                            if item.is_live {
                                                span { class: "badge red", "Live" }
                                            }
                                            if !item.embeddable {
                                                span { class: "badge red", "Can't embed" }
                                            }
                                            if item.region_blocked {
                                                span { class: "badge red", "Region blocked" }
                                            }
                                        }
                                        div { class: "dur", "{item.channel_title} · {duration_text}" }
                                    }
                                    button { class: "mini",
                                        onclick: move |_| send(UiCommand::AddYoutubeToQueue { video_id: add_id.clone() }),
                                        "+ Queue"
                                    }
                                    button { class: "mini",
                                        disabled: !playable,
                                        onclick: move |_| {
                                            pending_watch.set(Some(watch_title.clone()));
                                            send(UiCommand::AddYoutubeToQueue { video_id: watch_id.clone() });
                                        },
                                        "▶ Watch"
                                    }
                                }
                            }
                        }
                    }
                }
            },
        }
    }
}
