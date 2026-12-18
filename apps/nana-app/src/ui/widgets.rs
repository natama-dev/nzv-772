use dioxus::prelude::*;

#[component]
pub fn Logo() -> Element {
    rsx! {
        div { class: "logo",
            "Nana ", span { class: "pink", "Imut" }
            small { "Watch together, just the two of you" }
        }
    }
}

#[component]
pub fn Avatar(name: String, avatar: Option<String>, partner: bool, big: bool) -> Element {
    let initial = name
        .chars()
        .next()
        .unwrap_or('N')
        .to_uppercase()
        .to_string();
    let class = match (partner, big) {
        (true, true) => "ava b big",
        (true, false) => "ava b",
        (false, true) => "ava big",
        (false, false) => "ava",
    };
    rsx! {
        div { class: "{class}",
            if let Some(src) = avatar {
                img { src: "{src}", alt: "{name}" }
            } else {
                "{initial}"
            }
        }
    }
}

#[component]
pub fn PartnerPresence(online: bool, name: String) -> Element {
    rsx! {
        if online {
            span { class: "online", "● {name} online" }
        } else {
            span { class: "offline", "○ {name} offline" }
        }
    }
}
