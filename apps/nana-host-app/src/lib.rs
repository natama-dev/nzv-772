pub mod controller;
pub mod platform;
pub mod view;

#[cfg(any(windows, target_os = "android"))]
pub mod ui;
