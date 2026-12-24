pub mod auth;
pub mod home;
pub mod library;
pub mod pin;
pub mod profile;
pub mod queue;
pub mod settings;
pub mod style;
pub mod watch;
pub mod widgets;
pub mod yt;

use crate::bridge;
use crate::config::AppConfig;
use crate::runtime::{self, RuntimeHandle, Snapshot, UiCommand, YtShared};
use dioxus::prelude::*;
use nana_client::pin::PinGuard;
use std::sync::{Arc, Mutex, OnceLock};

pub static RUNTIME: OnceLock<RuntimeHandle> = OnceLock::new();
pub static YT_SHARED: OnceLock<Arc<Mutex<YtShared>>> = OnceLock::new();
static PENDING_PIN_JSON: Mutex<Option<String>> = Mutex::new(None);
static CONFIG_DIR: OnceLock<std::path::PathBuf> = OnceLock::new();

pub fn send(command: UiCommand) {
    if let Some(handle) = RUNTIME.get() {
        handle.send(command);
    }
}

pub fn yt_shared() -> Arc<Mutex<YtShared>> {
    YT_SHARED
        .get_or_init(|| Arc::new(Mutex::new(YtShared::default())))
        .clone()
}

pub fn save_pin_guard(guard: &PinGuard) {
    let json = guard.to_json();
    if RUNTIME.get().is_some() {
        send(UiCommand::SetPinJson(json));
    } else if let Ok(mut slot) = PENDING_PIN_JSON.lock() {
        *slot = Some(json);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Home,
    Watch,
    Queue,
    Library,
    Profile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Splash,
    Pin,
    HiddenMenu,
    Auth,
    Main,
    SessionEnded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthView {
    Login,
    Register,
    Forgot,
}

#[derive(Clone, Copy)]
pub struct AppState {
    pub snap: Signal<Snapshot>,
    pub screen: Signal<Screen>,
    pub tab: Signal<Tab>,
    pub auth_view: Signal<AuthView>,
    pub tick: Signal<u64>,
    pub guard: Signal<PinGuard>,
    pub settings_open: Signal<bool>,
    pub pin_change: Signal<bool>,
}

pub fn app_state() -> AppState {
    use_context::<AppState>()
}

fn ensure_runtime() -> bool {
    if RUNTIME.get().is_some() {
        return true;
    }
    if !bridge::is_ready() {
        return false;
    }
    let dir = bridge::files_dir();
    let _ = CONFIG_DIR.set(dir.clone());
    let mut config = AppConfig::load(&dir);
    if let Ok(mut slot) = PENDING_PIN_JSON.lock() {
        if let Some(json) = slot.take() {
            config.pin_json = json;
        }
    }
    let handle = runtime::start(dir, config, yt_shared());
    let _ = RUNTIME.set(handle);
    true
}

#[component]
pub fn App() -> Element {
    let initial_guard = {
        let dir = bridge::files_dir();
        let config = AppConfig::load(&dir);
        PinGuard::from_json(&config.pin_json).unwrap_or_default()
    };
    let mut state = AppState {
        snap: use_signal(Snapshot::default),
        screen: use_signal(|| Screen::Splash),
        tab: use_signal(|| Tab::Home),
        auth_view: use_signal(|| AuthView::Login),
        tick: use_signal(|| 0u64),
        guard: use_signal(|| initial_guard),
        settings_open: use_signal(|| false),
        pin_change: use_signal(|| false),
    };
    use_context_provider(|| state);
    let mut toast = use_signal(|| None::<(u64, String, i64)>);
    let mut last_version = use_signal(|| 0u64);
    let mut last_toast_seq = use_signal(|| 0u64);
    let mut last_session_ended = use_signal(|| 0u64);
    let mut last_pin_cleared = use_signal(|| 0u64);
    let mut last_chat_visible = use_signal(|| false);
    let mut last_watch_visible = use_signal(|| false);
    let mut splash_ticks = use_signal(|| 0u32);

    use_future(move || async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            let tick_value = *state.tick.read() + 1;
            state.tick.set(tick_value);
            if !ensure_runtime() {
                let count = *splash_ticks.read() + 1;
                splash_ticks.set(count);
                if count > 50 {
                    let dir = bridge::files_dir();
                    let _ = CONFIG_DIR.set(dir.clone());
                    let config = AppConfig::load(&dir);
                    let handle = runtime::start(dir, config, yt_shared());
                    let _ = RUNTIME.set(handle);
                }
            }
            if let Some(handle) = RUNTIME.get() {
                let version = handle.version();
                if version != *last_version.read() {
                    last_version.set(version);
                    let snapshot = handle.snapshot();
                    if let Some((seq, text)) = &snapshot.toast {
                        if *seq > *last_toast_seq.read() {
                            last_toast_seq.set(*seq);
                            toast.set(Some((*seq, text.clone(), runtime::now_ms())));
                        }
                    }
                    state.snap.set(snapshot);
                }
            }
            let snapshot = state.snap.read().clone();
            if snapshot.session_ended_seq != *last_session_ended.read() {
                last_session_ended.set(snapshot.session_ended_seq);
                if *state.screen.read() == Screen::Main {
                    state.screen.set(Screen::SessionEnded);
                }
            }
            if snapshot.pin_cleared_seq != *last_pin_cleared.read() {
                last_pin_cleared.set(snapshot.pin_cleared_seq);
                state.guard.set(PinGuard::new());
                state.pin_change.set(false);
                state.screen.set(Screen::Pin);
            }
            let screen = *state.screen.read();
            if screen == Screen::Splash && RUNTIME.get().is_some() {
                state.screen.set(Screen::Pin);
            }
            if screen == Screen::Auth && matches!(snapshot.auth, runtime::AuthState::LoggedIn) {
                state.screen.set(Screen::Main);
                state.tab.set(Tab::Home);
                bridge::request_notification_permission();
            }
            if screen == Screen::Main && matches!(snapshot.auth, runtime::AuthState::LoggedOut) {
                state.screen.set(Screen::Auth);
                state.settings_open.set(false);
            }
            let chat_visible = screen == Screen::Main && *state.tab.read() == Tab::Watch;
            if chat_visible != *last_chat_visible.read() {
                last_chat_visible.set(chat_visible);
                send(UiCommand::SetChatVisible(chat_visible));
            }
            let watch_visible = screen == Screen::Main && *state.tab.read() == Tab::Watch;
            if watch_visible != *last_watch_visible.read() {
                last_watch_visible.set(watch_visible);
                send(UiCommand::SetWatchVisible(watch_visible));
                if !watch_visible {
                    bridge::player_set_rect(0, 0, 0, 0, false);
                    bridge::set_fullscreen(false);
                }
            }
            if tick_value % 2 == 0 {
                yt::tick().await;
            }
            if watch_visible && tick_value % 2 == 0 {
                watch::sync_player_rect().await;
            }
            let toast_shown_at = toast.read().clone().map(|(_, _, shown_at)| shown_at);
            if let Some(shown_at) = toast_shown_at {
                if runtime::now_ms() - shown_at > 3_200 {
                    toast.set(None);
                }
            }
        }
    });

    let screen = *state.screen.read();
    let toast_value = toast.read().clone();
    rsx! {
        style { "{style::MAIN_CSS}" }
        div { id: "app-root",
            match screen {
                Screen::Splash => rsx! {
                    div { class: "screen",
                        div { class: "logo", "Nana ", span { class: "pink", "Imut" } }
                        div { class: "empty", "Loading…" }
                    }
                },
                Screen::Pin => rsx! { pin::PinScreen {} },
                Screen::HiddenMenu => rsx! { pin::HiddenMenuScreen {} },
                Screen::Auth => rsx! { auth::AuthScreen {} },
                Screen::SessionEnded => rsx! {
                    div { class: "screen",
                        div { class: "logo", "Nana ", span { class: "pink", "Imut" } }
                        div { class: "cont", style: "text-align:center",
                            h3 { "Session ended" }
                            p { class: "st", "Your place was saved. See you next movie night." }
                            button { class: "bigbtn",
                                onclick: move |_| {
                                    state.tab.set(Tab::Home);
                                    state.screen.set(Screen::Main);
                                },
                                "Back to Home"
                            }
                        }
                    }
                },
                Screen::Main => rsx! { MainShell {} },
            }
            if let Some((_, text, _)) = toast_value {
                div { class: "toast", "{text}" }
            }
        }
    }
}

#[component]
fn MainShell() -> Element {
    let mut state = app_state();
    let snapshot = state.snap.read().clone();
    if snapshot.in_pip {
        return rsx! { watch::WatchScreen {} };
    }
    let tab = *state.tab.read();
    let settings_open = *state.settings_open.read();
    rsx! {
        div { class: "screen",
            if snapshot.host_offline {
                div { class: "banner",
                    "Host is offline — ask your partner to start Nana Host. "
                    button { class: "mini",
                        onclick: move |_| send(UiCommand::ForceResync),
                        "Try Again"
                    }
                }
            }
            div { class: "scroll",
                if settings_open {
                    settings::SettingsScreen {}
                } else {
                    match tab {
                        Tab::Home => rsx! { home::HomeScreen {} },
                        Tab::Watch => rsx! { watch::WatchScreen {} },
                        Tab::Queue => rsx! { queue::QueueScreen {} },
                        Tab::Library => rsx! { library::LibraryScreen {} },
                        Tab::Profile => rsx! { profile::ProfileScreen {} },
                    }
                }
            }
            div { class: "tabs",
                TabButton { tab: Tab::Home, icon: "⌂", label: "Home" }
                TabButton { tab: Tab::Watch, icon: "▶", label: "Watch" }
                TabButton { tab: Tab::Queue, icon: "≣", label: "Queue" }
                TabButton { tab: Tab::Library, icon: "▦", label: "Library" }
                TabButton { tab: Tab::Profile, icon: "☺", label: "Profile" }
            }
        }
    }
}

#[component]
fn TabButton(tab: Tab, icon: &'static str, label: &'static str) -> Element {
    let mut state = app_state();
    let active = *state.tab.read() == tab && !*state.settings_open.read();
    rsx! {
        button {
            class: if active { "act" } else { "" },
            onclick: move |_| {
                state.settings_open.set(false);
                state.tab.set(tab);
                if tab == Tab::Library {
                    send(UiCommand::FetchLibrary);
                }
            },
            span { class: "ic", "{icon}" }
            "{label}"
        }
    }
}
