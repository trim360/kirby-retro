#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod cli;
mod player;
mod theme;
mod wifi;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() {
    cli::attach_console();
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(cli::run(args));
}
