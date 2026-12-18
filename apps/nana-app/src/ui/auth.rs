use super::{app_state, send, AuthView};
use crate::runtime::{AuthState, UiCommand};
use dioxus::prelude::*;

#[component]
pub fn AuthScreen() -> Element {
    let mut state = app_state();
    let view = *state.auth_view.read();
    rsx! {
        div { class: "screen",
            super::widgets::Logo {}
            div { class: "scroll",
                match view {
                    AuthView::Login => rsx! { LoginForm {} },
                    AuthView::Register => rsx! { RegisterForm {} },
                    AuthView::Forgot => rsx! { ForgotForm {} },
                }
            }
        }
    }
}

#[component]
fn LoginForm() -> Element {
    let mut state = app_state();
    let snapshot = state.snap.read().clone();
    let mut username = use_signal(|| snapshot.username.clone());
    let mut password = use_signal(String::new);
    let busy = matches!(snapshot.auth, AuthState::Busy(_));
    let busy_text = match &snapshot.auth {
        AuthState::Busy(text) => text.clone(),
        _ => String::new(),
    };
    let error_text = match &snapshot.auth {
        AuthState::Error(text) => Some(text.clone()),
        _ => None,
    };
    rsx! {
        p { class: "st", style: "text-align:center", "Log in to your account" }
        div { class: "field",
            label { "Username" }
            input { class: "search",
                value: "{username.read()}",
                oninput: move |event| username.set(event.value()),
            }
        }
        div { class: "field",
            label { "Password" }
            input { class: "search", r#type: "password",
                value: "{password.read()}",
                oninput: move |event| password.set(event.value()),
            }
        }
        if let Some(error) = error_text {
            div { class: "errbox", "{error}" }
        }
        if snapshot.host_offline {
            div { class: "banner", "Host is offline · ask your partner to start Nana Host, then try again." }
        }
        button { class: "bigbtn",
            disabled: busy,
            onclick: move |_| {
                send(UiCommand::Login {
                    username: username.read().trim().to_string(),
                    password: password.read().clone(),
                });
            },
            if busy { "{busy_text}" } else { "Log In" }
        }
        button { class: "link",
            onclick: move |_| state.auth_view.set(AuthView::Register),
            "New here? Create your account"
        }
        button { class: "link",
            onclick: move |_| state.auth_view.set(AuthView::Forgot),
            "Forgot password? Ask your partner"
        }
        p { class: "st", style: "text-align:center;margin-top:18px", "Server: {snapshot.server}" }
    }
}

#[component]
fn RegisterForm() -> Element {
    let mut state = app_state();
    let snapshot = state.snap.read().clone();
    let mut code = use_signal(String::new);
    let mut username = use_signal(String::new);
    let mut display_name = use_signal(String::new);
    let mut password = use_signal(String::new);
    let mut confirm = use_signal(String::new);
    let mut local_error = use_signal(|| None::<String>);
    let busy = matches!(snapshot.auth, AuthState::Busy(_));
    let error_text = match &snapshot.auth {
        AuthState::Error(text) => Some(text.clone()),
        _ => None,
    };
    rsx! {
        p { class: "st", style: "text-align:center", "Create Account · Pairing required" }
        match &snapshot.auth {
            AuthState::PairWaiting => rsx! {
                div { class: "cont", style: "text-align:center",
                    h3 { "Waiting for your partner" }
                    p { class: "st", "Keep this screen open. When your partner pairs their phone, both phones show the same 4 words." }
                }
            },
            AuthState::PairWords { words } => {
                let words = words.clone();
                rsx! {
                    div { class: "cont", style: "text-align:center",
                        h3 { "Check the 4 words" }
                        p { class: "st", "Read them aloud on your call. Both phones must show the same words." }
                        div { class: "words",
                            for word in words {
                                span { "{word}" }
                            }
                        }
                        button { class: "bigbtn",
                            onclick: move |_| send(UiCommand::ConfirmPairWords),
                            "They match"
                        }
                    }
                }
            },
            _ => rsx! {
                div { class: "field",
                    label { "Pairing code from Nana Host" }
                    input { class: "search",
                        value: "{code.read()}",
                        placeholder: "6-digit code",
                        oninput: move |event| code.set(event.value()),
                    }
                }
                p { class: "st", "Read it from Nana Host (Gerät koppeln) on a call. Never send it by chat." }
                div { class: "field",
                    label { "Username (permanent)" }
                    input { class: "search",
                        value: "{username.read()}",
                        oninput: move |event| username.set(event.value()),
                    }
                }
                div { class: "field",
                    label { "Display name" }
                    input { class: "search",
                        value: "{display_name.read()}",
                        oninput: move |event| display_name.set(event.value()),
                    }
                }
                div { class: "field",
                    label { "Password (min. 8 characters)" }
                    input { class: "search", r#type: "password",
                        value: "{password.read()}",
                        oninput: move |event| password.set(event.value()),
                    }
                }
                div { class: "field",
                    label { "Confirm password" }
                    input { class: "search", r#type: "password",
                        value: "{confirm.read()}",
                        oninput: move |event| confirm.set(event.value()),
                    }
                }
                if let Some(error) = local_error.read().clone() {
                    div { class: "errbox", "{error}" }
                }
                if let Some(error) = error_text.clone() {
                    div { class: "errbox", "{error}" }
                }
                if snapshot.host_offline {
                    div { class: "banner", "Host is offline · ask your partner to start Nana Host, then try again." }
                }
                button { class: "bigbtn",
                    disabled: busy,
                    onclick: move |_| {
                        let user = username.read().trim().to_string();
                        let name = display_name.read().trim().to_string();
                        let pass = password.read().clone();
                        if code.read().trim().is_empty() {
                            local_error.set(Some("Enter the pairing code from Nana Host".to_string()));
                            return;
                        }
                        if user.is_empty() || name.is_empty() {
                            local_error.set(Some("Username and display name are required".to_string()));
                            return;
                        }
                        if pass.len() < 8 {
                            local_error.set(Some("Password needs at least 8 characters".to_string()));
                            return;
                        }
                        if pass != *confirm.read() {
                            local_error.set(Some("Passwords do not match".to_string()));
                            return;
                        }
                        local_error.set(None);
                        send(UiCommand::Pair {
                            code: code.read().trim().to_string(),
                            username: user,
                            password: pass,
                            display_name: name,
                        });
                    },
                    if busy { "Pairing…" } else { "Create Account" }
                }
            },
        }
        button { class: "link",
            onclick: move |_| state.auth_view.set(AuthView::Login),
            "Already have an account? Log in"
        }
    }
}

#[component]
fn ForgotForm() -> Element {
    let mut state = app_state();
    let snapshot = state.snap.read().clone();
    let mut username = use_signal(|| snapshot.username.clone());
    let mut code = use_signal(String::new);
    let mut new_password = use_signal(String::new);
    let mut local_error = use_signal(|| None::<String>);
    rsx! {
        p { class: "st", style: "text-align:center", "Partner reset code" }
        p { class: "st", style: "text-align:center", "Your partner approves on their phone and reads you a one-time code. Use it to set a new password." }
        div { class: "field",
            label { "Username" }
            input { class: "search",
                value: "{username.read()}",
                oninput: move |event| username.set(event.value()),
            }
        }
        div { class: "field",
            label { "Reset code" }
            input { class: "search",
                value: "{code.read()}",
                placeholder: "6-digit code",
                oninput: move |event| code.set(event.value()),
            }
        }
        div { class: "field",
            label { "New password (min. 8 characters)" }
            input { class: "search", r#type: "password",
                value: "{new_password.read()}",
                oninput: move |event| new_password.set(event.value()),
            }
        }
        if let Some(error) = local_error.read().clone() {
            div { class: "errbox", "{error}" }
        }
        if snapshot.host_offline {
            div { class: "banner", "Host is offline · ask your partner to start Nana Host, then try again." }
        }
        button { class: "bigbtn",
            onclick: move |_| {
                if username.read().trim().is_empty() || code.read().trim().is_empty() {
                    local_error.set(Some("Username and reset code are required".to_string()));
                    return;
                }
                if new_password.read().len() < 8 {
                    local_error.set(Some("Password needs at least 8 characters".to_string()));
                    return;
                }
                local_error.set(None);
                send(UiCommand::CompletePasswordReset {
                    username: username.read().trim().to_string(),
                    code: code.read().trim().to_string(),
                    new_password: new_password.read().clone(),
                });
            },
            "Set new password"
        }
        button { class: "link",
            onclick: move |_| state.auth_view.set(AuthView::Login),
            "Back to log in"
        }
    }
}
