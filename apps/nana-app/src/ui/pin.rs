use super::{app_state, save_pin_guard, send, Screen, Tab};
use crate::bridge;
use crate::logbuf;
use crate::logic::diagnostics::{diagnostic_lines, export_log_text, DiagnosticsInput};
use crate::logic::pin_pad::{CodePad, PinPad, PinPadEffect, PinPadMessage, PinPadMode};
use crate::logic::server_change::{
    ServerChangeEffect, ServerChangeError, ServerChangeFlow, ServerChangeState, DEFAULT_SERVER,
};
use crate::runtime::{self, UiCommand};
use dioxus::prelude::*;
use nana_core::PROTOCOL_VERSION;

fn pin_message_text(message: PinPadMessage) -> (String, bool) {
    match message {
        PinPadMessage::None => (String::new(), false),
        PinPadMessage::WrongPin { attempts_remaining } => (
            format!("Wrong PIN · {} attempt(s) left", attempts_remaining),
            true,
        ),
        PinPadMessage::Locked { remaining_secs } => (
            format!(
                "Locked · try again in {}",
                crate::logic::format::format_countdown_secs(remaining_secs)
            ),
            true,
        ),
        PinPadMessage::PinTooShort => ("PIN needs at least 4 digits".to_string(), true),
        PinPadMessage::PinsDoNotMatch => ("PINs do not match · start again".to_string(), true),
        PinPadMessage::ForbiddenPin => ("That PIN is not allowed".to_string(), true),
        PinPadMessage::PinCreated => ("PIN created".to_string(), false),
    }
}

#[component]
pub fn PinScreen() -> Element {
    let mut state = app_state();
    let pin_change = *state.pin_change.read();
    let mut pad = use_signal(|| {
        let guard = state.guard.read().clone();
        if guard.is_set() && !pin_change {
            let mut pad = PinPad::new_unlock();
            pad.set_locked_until(guard.locked_until(), runtime::now_secs());
            pad
        } else if pin_change {
            PinPad::new_unlock()
        } else {
            PinPad::new_create()
        }
    });
    let mut code_pad = use_signal(CodePad::new);
    let mut show_reset = use_signal(|| false);
    let mut verified_for_change = use_signal(|| false);
    let tick = *state.tick.read();
    let _ = tick;
    let now = runtime::now_secs();
    {
        let mut current = pad.write();
        current.tick(now);
    }
    let mode = pad.read().mode();
    let dots = pad.read().dots();
    let message = pad.read().message();
    let shake = pad.read().shake_counter();
    let locked = pad.read().is_locked(now);
    let (message_text, is_error) = pin_message_text(message);
    let title = match (mode, pin_change, *verified_for_change.read()) {
        (PinPadMode::Unlock, true, false) => "Enter your current PIN",
        (PinPadMode::Unlock, _, _) => "Enter your PIN",
        (PinPadMode::CreateFirst, true, true) => "Choose a new PIN",
        (PinPadMode::CreateFirst, _, _) => "Create your PIN",
        (PinPadMode::CreateConfirm, _, _) => "Confirm your PIN",
    };
    let dots_class = if shake % 2 == 1 { "dots shake" } else { "dots" };
    rsx! {
        div { class: "screen",
            super::widgets::Logo {}
            p { class: "st", style: "text-align:center", "{title}" }
            div { class: "{dots_class}",
                for index in 0..8usize {
                    i { class: if index < dots { "on" } else { "" }, style: if index < 4 || index < dots { "" } else { "opacity:.35" } }
                }
            }
            div { class: if is_error { "pinmsg err" } else { "pinmsg" }, "{message_text}" }
            div { class: "pad",
                for digit in [1u8, 2, 3, 4, 5, 6, 7, 8, 9] {
                    button {
                        disabled: locked && mode == PinPadMode::Unlock,
                        onclick: move |_| {
                            let effect = pad.write().digit(digit);
                            if let Some(PinPadEffect::OpenHiddenMenu) = effect {
                                state.screen.set(Screen::HiddenMenu);
                            }
                        },
                        "{digit}"
                    }
                }
                button {
                    onclick: move |_| {
                        pad.write().clear();
                    },
                    "C"
                }
                button {
                    disabled: locked && mode == PinPadMode::Unlock,
                    onclick: move |_| {
                        let effect = pad.write().digit(0);
                        if let Some(PinPadEffect::OpenHiddenMenu) = effect {
                            state.screen.set(Screen::HiddenMenu);
                        }
                    },
                    "0"
                }
                button {
                    onclick: move |_| {
                        pad.write().backspace();
                    },
                    "⌫"
                }
            }
            button { class: "bigbtn",
                disabled: locked && mode == PinPadMode::Unlock,
                onclick: move |_| {
                    let now = runtime::now_secs();
                    let effect = pad.write().submit(now);
                    match effect {
                        Some(PinPadEffect::Verify(pin)) => {
                            let mut guard = state.guard.read().clone();
                            let result = guard.verify(&pin, now);
                            state.guard.set(guard.clone());
                            save_pin_guard(&guard);
                            let outcome = pad.write().apply_verify_result(result, now);
                            if let Some(PinPadEffect::Unlocked) = outcome {
                                if pin_change && !*verified_for_change.read() {
                                    verified_for_change.set(true);
                                    pad.write().start_create();
                                } else {
                                    state.pin_change.set(false);
                                    let snapshot = state.snap.read().clone();
                                    if matches!(snapshot.auth, runtime::AuthState::LoggedIn) {
                                        state.tab.set(Tab::Home);
                                        state.screen.set(Screen::Main);
                                    } else {
                                        state.screen.set(Screen::Auth);
                                    }
                                }
                            }
                        }
                        Some(PinPadEffect::PinCreated(pin)) => {
                            let mut guard = state.guard.read().clone();
                            if guard.set_pin(&pin) {
                                state.guard.set(guard.clone());
                                save_pin_guard(&guard);
                            }
                            state.pin_change.set(false);
                            verified_for_change.set(false);
                            let snapshot = state.snap.read().clone();
                            if matches!(snapshot.auth, runtime::AuthState::LoggedIn) {
                                state.tab.set(Tab::Home);
                                state.screen.set(Screen::Main);
                            } else {
                                state.screen.set(Screen::Auth);
                            }
                        }
                        Some(PinPadEffect::OpenHiddenMenu) => {
                            state.screen.set(Screen::HiddenMenu);
                        }
                        _ => {}
                    }
                },
                if mode == PinPadMode::CreateConfirm { "Confirm" } else if mode == PinPadMode::CreateFirst { "Continue" } else { "Unlock" }
            }
            if mode == PinPadMode::Unlock && !pin_change {
                button { class: "link",
                    onclick: move |_| {
                        let next = !*show_reset.read();
                        show_reset.set(next);
                        code_pad.write().clear();
                    },
                    "Locked out? Ask your partner for a reset code"
                }
            }
            if *show_reset.read() {
                div { class: "cont",
                    h3 { "Partner reset code" }
                    p { class: "st", "Your partner approves on their phone and reads you a 6-digit code. Enter it to set a new PIN." }
                    div { class: "dots",
                        for index in 0..6usize {
                            i { class: if index < code_pad.read().dots() { "on" } else { "" } }
                        }
                    }
                    div { class: "pad",
                        for digit in [1u8, 2, 3, 4, 5, 6, 7, 8, 9] {
                            button {
                                onclick: move |_| {
                                    if let Some(code) = code_pad.write().digit(digit) {
                                        send(UiCommand::CompletePinReset { code });
                                    }
                                },
                                "{digit}"
                            }
                        }
                        button { onclick: move |_| code_pad.write().clear(), "C" }
                        button {
                            onclick: move |_| {
                                if let Some(code) = code_pad.write().digit(0) {
                                    send(UiCommand::CompletePinReset { code });
                                }
                            },
                            "0"
                        }
                        button { onclick: move |_| code_pad.write().backspace(), "⌫" }
                    }
                }
            }
        }
    }
}

#[component]
pub fn ServerChangePanel(require_password: bool, on_done: EventHandler<()>) -> Element {
    let mut state = app_state();
    let snapshot = state.snap.read().clone();
    let mut flow = use_signal(|| ServerChangeFlow::new(&snapshot.server));
    let mut input = use_signal(|| snapshot.server.clone());
    let mut password = use_signal(String::new);
    let mut local_error = use_signal(|| None::<String>);
    let mut last_password_check = use_signal(|| 0u64);
    let mut applied = use_signal(|| false);
    if let Some((seq, ok)) = snapshot.password_check {
        if seq != *last_password_check.read() {
            last_password_check.set(seq);
            if let Some(effect) = flow.write().password_result(ok) {
                if let ServerChangeEffect::Rejected(error) = effect {
                    local_error.set(Some(server_error_text(error)));
                }
            }
        }
    }
    let flow_state = flow.read().state().clone();
    let test_summary = snapshot.connection_test.as_ref().map(|test| test.summary());
    rsx! {
        div { class: "sheet",
            h3 { "Server" }
            p { class: "st", "Backend address · current: {snapshot.server}" }
            div { class: "field",
                label { "Server address" }
                input { class: "search",
                    value: "{input.read()}",
                    placeholder: "{DEFAULT_SERVER}",
                    oninput: move |event| input.set(event.value()),
                }
            }
            if let Some(summary) = test_summary {
                div { class: if snapshot.connection_test.as_ref().map(|test| test.ok).unwrap_or(false) { "okbox" } else { "errbox" }, "{summary}" }
            }
            if let Some(error) = local_error.read().clone() {
                div { class: "errbox", "{error}" }
            }
            match flow_state {
                ServerChangeState::Idle | ServerChangeState::Applied { .. } => rsx! {
                    div { class: "row",
                        button { class: "btn",
                            onclick: move |_| {
                                send(UiCommand::TestConnection { server: input.read().clone() });
                            },
                            "Test connection"
                        }
                        button { class: "btn main",
                            onclick: move |_| {
                                local_error.set(None);
                                if require_password {
                                    if let Some(effect) = flow.write().begin(&input.read().clone()) {
                                        if let ServerChangeEffect::Rejected(error) = effect {
                                            local_error.set(Some(server_error_text(error)));
                                        }
                                    }
                                } else {
                                    match crate::logic::server_change::normalize_server(&input.read().clone()) {
                                        Some(server) => {
                                            send(UiCommand::ApplyServer { server });
                                            applied.set(true);
                                            on_done.call(());
                                        }
                                        None => local_error.set(Some(server_error_text(ServerChangeError::InvalidAddress))),
                                    }
                                }
                            },
                            "Save"
                        }
                    }
                    button { class: "ghostbtn",
                        onclick: move |_| {
                            input.set(DEFAULT_SERVER.to_string());
                            if require_password {
                                local_error.set(None);
                                if let Some(effect) = flow.write().begin_reset_to_default() {
                                    if let ServerChangeEffect::Rejected(error) = effect {
                                        local_error.set(Some(server_error_text(error)));
                                    }
                                }
                            }
                        },
                        "Reset to default server"
                    }
                },
                ServerChangeState::AwaitingPassword { pending } => rsx! {
                    div { class: "field",
                        label { "Account password" }
                        input { class: "search", r#type: "password",
                            value: "{password.read()}",
                            oninput: move |event| password.set(event.value()),
                        }
                    }
                    p { class: "st", "Changing to {pending} needs your account password." }
                    div { class: "row",
                        button { class: "btn",
                            onclick: move |_| {
                                flow.write().cancel();
                                password.set(String::new());
                            },
                            "Cancel"
                        }
                        button { class: "btn main",
                            onclick: move |_| {
                                let effect = flow.write().submit_password(&password.read().clone());
                                match effect {
                                    ServerChangeEffect::VerifyPassword { password: value } => {
                                        send(UiCommand::VerifyPassword { password: value });
                                    }
                                    ServerChangeEffect::Rejected(error) => {
                                        local_error.set(Some(server_error_text(error)));
                                    }
                                    _ => {}
                                }
                            },
                            "Verify"
                        }
                    }
                },
                ServerChangeState::AwaitingRepairConfirm { pending } => rsx! {
                    div { class: "banner", "This device must pair again after changing to {pending}. Your PIN stays, but watch data on this phone is reset." }
                    div { class: "row",
                        button { class: "btn",
                            onclick: move |_| {
                                flow.write().cancel();
                                password.set(String::new());
                            },
                            "Cancel"
                        }
                        button { class: "btn main",
                            onclick: move |_| {
                                if let Some(ServerChangeEffect::ApplyServer { server, .. }) = flow.write().confirm_repair() {
                                    send(UiCommand::ApplyServer { server });
                                    applied.set(true);
                                    on_done.call(());
                                }
                            },
                            "Change server"
                        }
                    }
                },
            }
            if *applied.read() {
                div { class: "okbox", "Server changed. Pair this device again." }
            }
        }
    }
}

fn server_error_text(error: ServerChangeError) -> String {
    match error {
        ServerChangeError::InvalidAddress => "That server address is not valid".to_string(),
        ServerChangeError::SameAsCurrent => "That is already the current server".to_string(),
        ServerChangeError::EmptyPassword => "Enter your account password".to_string(),
        ServerChangeError::WrongPassword => "Wrong password".to_string(),
    }
}

#[component]
pub fn HiddenMenuScreen() -> Element {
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
    let require_password = snapshot.paired;
    rsx! {
        div { class: "screen",
            div { class: "bar",
                b { "Hidden Menu" }
                span { "51626" }
            }
            div { class: "scroll",
                ServerChangePanel { require_password: require_password, on_done: move |_| {} }
                div { class: "sheet",
                    h3 { "Diagnostics" }
                    for line in lines {
                        div { class: "srow",
                            span { "{line.label}" }
                            span { class: "st", "{line.value}" }
                        }
                    }
                }
                button { class: "ghostbtn",
                    onclick: move |_| send(UiCommand::ForceResync),
                    "Force resync"
                }
                button { class: "ghostbtn",
                    onclick: move |_| send(UiCommand::ClearCache),
                    "Clear cache"
                }
                button { class: "ghostbtn",
                    onclick: move |_| {
                        let text = export_log_text(&logbuf::lines(), &input);
                        bridge::share_text("Nana Imut diagnostics", &text);
                    },
                    "Export logs"
                }
                button { class: "bigbtn",
                    onclick: move |_| state.screen.set(Screen::Pin),
                    "Back to PIN"
                }
            }
        }
    }
}
