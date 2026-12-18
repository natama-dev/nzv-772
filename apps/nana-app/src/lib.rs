pub mod config;
pub mod logbuf;
pub mod logic;

#[cfg(target_os = "android")]
pub mod bridge;
#[cfg(target_os = "android")]
pub mod runtime;
#[cfg(target_os = "android")]
pub mod ui;

#[cfg(target_os = "android")]
#[allow(dead_code)]
mod android_ffi {
    #[manganis::ffi("android")]
    extern "Kotlin" {
        pub type NanaBridge;
    }
}
