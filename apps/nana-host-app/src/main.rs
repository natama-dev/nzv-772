#[cfg(windows)]
fn main() {
    dioxus::LaunchBuilder::desktop()
        .with_cfg(
            dioxus::desktop::Config::new()
                .with_close_behaviour(dioxus::desktop::WindowCloseBehaviour::WindowHides)
                .with_window(
                    dioxus::desktop::WindowBuilder::new()
                        .with_title(nana_host::strings::STRINGS_DE.app_title)
                        .with_inner_size(dioxus::desktop::LogicalSize::new(480.0, 780.0)),
                )
                .with_menu(None::<dioxus::desktop::muda::Menu>),
        )
        .launch(nana_host_app::ui::App);
}

#[cfg(target_os = "android")]
fn main() {
    dioxus::launch(nana_host_app::ui::App);
}

#[cfg(not(any(windows, target_os = "android")))]
fn main() {
    println!("Nana Host");
}
