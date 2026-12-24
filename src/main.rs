#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod daemon;
mod engine;
mod ipc;
mod logging;
mod paths;
mod platform;
mod scheduler;
mod sources;
mod tray;
mod ui;

use anyhow::Result;
use ipc::{send_request, IpcRequest, SingleInstanceGuard};
use paths::AppPaths;

fn main() {
    if let Err(e) = run() {
        log_error!("Fatal error: {e:#}");
        eprintln!("Wallper error: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let paths = AppPaths::resolve()?;
    paths.ensure_dirs()?;
    logging::init(&paths);

    let args: Vec<String> = std::env::args().skip(1).collect();
    let first = args.first().map(|s| s.as_str());

    match first {
        Some("--ui") => return ui::run_ui(paths),
        Some("next") => {
            let _ = send_request(&IpcRequest::RotateNow)?;
            return Ok(());
        }
        Some("save") => {
            let _ = send_request(&IpcRequest::SaveCurrent)?;
            return Ok(());
        }
        Some("pause") | Some("resume") | Some("toggle-pause") => {
            let _ = send_request(&IpcRequest::TogglePause)?;
            return Ok(());
        }
        Some("quit") => {
            let _ = send_request(&IpcRequest::Quit)?;
            return Ok(());
        }
        Some("settings") => {
            if send_request(&IpcRequest::ShowSettings).is_ok() {
                return Ok(());
            }
            // Fall through to launch daemon + settings if not running yet
        }
        _ => {}
    }

    let is_background = first == Some("--background");

    match SingleInstanceGuard::try_acquire()? {
        Some(guard) => daemon::run_daemon(paths, is_background, guard),
        None => {
            // Daemon is already running: re-launching Wallper opens Settings (vital when tray icon is hidden)
            if !is_background {
                let _ = send_request(&IpcRequest::ShowSettings);
            }
            Ok(())
        }
    }
}
