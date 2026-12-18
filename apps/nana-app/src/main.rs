#[cfg(target_os = "android")]
fn main() {
    dioxus::launch(nana_app::ui::App);
}

#[cfg(not(target_os = "android"))]
fn main() {
    println!("nana-app runs on Android; build with dx bundle --platform android");
}
