//! Win32 damage overlay. Starts `arknights-damage-collector` as a child process, follows the
//! JSONL capture it writes, and draws per-operator damage in a click-through layered window
//! pinned to the game's client area. Runs on Windows and inside the game's Wine/Proton session.
#![cfg_attr(windows, windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(dead_code))]

mod capture;
mod operators;
mod options;
mod text;

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod collector;
#[cfg(windows)]
mod game;
#[cfg(windows)]
mod panel;

#[cfg(windows)]
fn main() {
    app::main();
}

/// NUL-terminated UTF-16 for Win32 string parameters.
#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("arknights-damage-overlay runs on Windows or inside the game's Wine/Proton session.");
    std::process::exit(1);
}
