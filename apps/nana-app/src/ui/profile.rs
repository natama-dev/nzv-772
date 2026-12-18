use super::{app_state, send, Screen};
use crate::bridge;
use crate::runtime::UiCommand;
use dioxus::prelude::*;

#[component]
pub fn ProfileScreen() -> Element {
    let mut state = app_state();
    let snapshot = state.snap.read().clone();
    let mut name_input = use_signal(|| snapshot.own_name.clone());
    let mut last_name = use_signal(|| snapshot.own_name.clone());
    if snapshot.own_name != *last_name.read() {
        last_name.set(snapshot.own_name.clone());
        if name_input.read().is_empty() {
            name_input.set(snapshot.own_name.clone());
        }
    }
    let reset_code = snapshot.reset_code.as_ref().map(|(_, code)| code.clone());
    rsx! {
        div { class: "bar",
            b { "Profile" }
            span { if snapshot.has_group { "Synced" } else { "Syncing…" } }
        }
        div { style: "display:flex;flex-direction:column;align-items:center;gap:8px;margin-top:10px",
            super::widgets::Avatar { name: snapshot.own_name.clone(), avatar: snapshot.own_avatar.clone(), partner: false, big: true }
            div { class: "nm", style: "font-size:19px", "{snapshot.own_name}" }
            div { class: "st", "@{snapshot.username} · This is how {snapshot.partner_name} sees you" }
            button { class: "mini",
                onclick: move |_| {
                    bridge::pick_photo();
                },
                "Change photo"
            }
        }
        div { class: "sheet",
            h3 { "Display name" }
            div { class: "field",
                input { class: "search",
                    value: "{name_input.read()}",
                    oninput: move |event| name_input.set(event.value()),
                }
            }
            button { class: "bigbtn",
                onclick: move |_| {
                    let name = name_input.read().trim().to_string();
                    if !name.is_empty() {
                        send(UiCommand::UpdateName(name));
                    }
                },
                "Save name"
            }
            div { class: "srow",
                span { "Username" }
                span { class: "st", "@{snapshot.username} · permanent" }
            }
        }
        div { class: "sheet",
            h3 { "Partner" }
            div { class: "who", style: "border:none;padding:0;background:none",
                super::widgets::Avatar { name: snapshot.partner_name.clone(), avatar: snapshot.partner_avatar.clone(), partner: true, big: false }
                div {
                    div { class: "nm", "{snapshot.partner_name}" }
                    div { class: "st",
                        if snapshot.partner_online { "● Online" } else { "○ Offline" }
                        if !snapshot.partner_username.is_empty() {
                            " · @{snapshot.partner_username}"
                        }
                    }
                }
            }
            div { class: "srow",
                span { "Paired device" }
                span { class: "st", if snapshot.has_group { "Verified · OpenMLS" } else { "Waiting" } }
            }
        }
        div { class: "sheet",
            h3 { "Help your partner" }
            p { class: "st", "Generate a one-time code and read it aloud on a call. Never send it by chat." }
            div { class: "row",
                button { class: "btn",
                    onclick: move |_| send(UiCommand::GeneratePasswordResetCode),
                    "Password reset code"
                }
                button { class: "btn",
                    onclick: move |_| send(UiCommand::GeneratePinResetCode),
                    "PIN reset code"
                }
            }
            if let Some(code) = reset_code {
                div { class: "codebig",
                    for digit in code.chars() {
                        div { "{digit}" }
                    }
                }
                p { class: "st", style: "text-align:center", "One-time code · read it aloud, do not send it" }
            }
        }
        div { class: "sheet",
            h3 { "Security" }
            div { class: "srow",
                span { "Change PIN" }
                button { class: "mini",
                    onclick: move |_| {
                        state.pin_change.set(true);
                        state.screen.set(Screen::Pin);
                    },
                    "Open"
                }
            }
            div { class: "srow",
                span { "Lock app" }
                button { class: "mini",
                    onclick: move |_| state.screen.set(Screen::Pin),
                    "Lock"
                }
            }
            div { class: "srow",
                span { "Settings" }
                button { class: "mini",
                    onclick: move |_| state.settings_open.set(true),
                    "Open"
                }
            }
        }
        button { class: "ghostbtn danger",
            onclick: move |_| send(UiCommand::Logout),
            "Log out"
        }
        p { class: "st", style: "text-align:center", "This device only" }
    }
}
