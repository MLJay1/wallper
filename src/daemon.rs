use crate::config::{AppState, Config};
use crate::engine::AppCore;
use crate::ipc::{spawn_ipc_server, IpcRequest, IpcResponse, SingleInstanceGuard, Snapshot};
use crate::paths::AppPaths;
use crate::platform::{current_platform, Platform};
use crate::scheduler::{next_rotation_delay, spawn_scheduler, SchedulerHandle};
use crate::tray::{TrayController, MENU_NEXT, MENU_PAUSE, MENU_QUIT, MENU_SAVE, MENU_SETTINGS};
use anyhow::{Context, Result};
use chrono::Utc;
use std::cell::RefCell;
use std::process::{Child, Command};
use std::sync::{Arc, OnceLock};
use tray_icon::menu::MenuEvent;
use tray_icon::{MouseButton, TrayIconEvent};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, PostMessageW, PostQuitMessage,
    RegisterClassW, TranslateMessage, CW_USEDEFAULT, MSG, PBT_APMRESUMEAUTOMATIC,
    PBT_APMRESUMESUSPEND, WINDOW_EX_STYLE, WM_APP, WM_POWERBROADCAST, WNDCLASSW, WS_OVERLAPPED,
};

const WM_WALLPER_SHOW_UI: u32 = WM_APP + 1;
const WM_WALLPER_SYNC_TRAY: u32 = WM_APP + 2;
const WM_WALLPER_QUIT: u32 = WM_APP + 3;

static SCHEDULER_FOR_WNDPROC: OnceLock<SchedulerHandle> = OnceLock::new();

struct DaemonUiState {
    tray: Option<TrayController>,
    ui_child: Option<Child>,
    core: Arc<AppCore>,
}

thread_local! {
    static DAEMON_UI: RefCell<Option<DaemonUiState>> = const { RefCell::new(None) };
}

pub fn run_daemon(
    paths: AppPaths,
    is_background_launch: bool,
    _guard: SingleInstanceGuard,
) -> Result<()> {
    let platform = current_platform();
    platform.enable_dpi_awareness();

    let (cfg, is_first_run) = Config::load_or_create(&paths)?;
    let state = AppState::load(&paths);

    // Ensure startup registry entry matches config on first run
    if is_first_run && cfg.behavior.launch_on_startup {
        let _ = platform.set_launch_on_startup(true);
    }

    let core = AppCore::new(paths, cfg.clone(), state);
    let scheduler = SchedulerHandle::new();
    let _ = SCHEDULER_FOR_WNDPROC.set(scheduler.clone());

    let hwnd = create_message_window()?;
    let hwnd_raw = hwnd.0 as isize;

    let initial_tray = if cfg.behavior.show_tray_icon {
        match TrayController::create(cfg.behavior.paused) {
            Ok(t) => Some(t),
            Err(e) => {
                crate::log_error!("Failed to initialize tray icon: {e:#}");
                None
            }
        }
    } else {
        None
    };

    DAEMON_UI.with(|cell| {
        *cell.borrow_mut() = Some(DaemonUiState {
            tray: initial_tray,
            ui_child: None,
            core: core.clone(),
        });
    });

    // Start background scheduler thread
    spawn_scheduler(core.clone(), scheduler.clone(), is_background_launch);

    // Start named pipe IPC server
    let core_ipc = core.clone();
    let sched_ipc = scheduler.clone();
    spawn_ipc_server(move |req| {
        handle_ipc_request(req, &core_ipc, &sched_ipc, hwnd_raw)
    });

    // Forward tray menu clicks & double-clicks cleanly without polling
    let core_menu = core.clone();
    let sched_menu = scheduler.clone();
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        match event.id().0.as_str() {
            MENU_NEXT => {
                sched_menu.request_rotate();
            }
            MENU_SAVE => {
                let c = core_menu.clone();
                std::thread::spawn(move || {
                    if let Err(e) = c.save_current_now() {
                        crate::log_warn!("Tray save failed: {e:#}");
                    }
                });
            }
            MENU_PAUSE => {
                if core_menu.toggle_pause().is_ok() {
                    sched_menu.wake();
                    post_daemon_msg(hwnd_raw, WM_WALLPER_SYNC_TRAY);
                }
            }
            MENU_SETTINGS => {
                post_daemon_msg(hwnd_raw, WM_WALLPER_SHOW_UI);
            }
            MENU_QUIT => {
                sched_menu.shutdown();
                post_daemon_msg(hwnd_raw, WM_WALLPER_QUIT);
            }
            _ => {}
        }
    }));

    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        if let TrayIconEvent::DoubleClick {
            button: MouseButton::Left,
            ..
        } = event
        {
            post_daemon_msg(hwnd_raw, WM_WALLPER_SHOW_UI);
        }
    }));

    // Open Settings UI automatically on first run or when launched directly by the user
    if !is_background_launch || is_first_run {
        post_daemon_msg(hwnd_raw, WM_WALLPER_SHOW_UI);
    }

    crate::log_info!("Wallper daemon started (background={is_background_launch}, tray={})", cfg.behavior.show_tray_icon);

    // Lightweight Win32 message loop (~0% CPU while idle)
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    // Cleanly drop tray icon before exit so no ghost icon lingers in taskbar
    DAEMON_UI.with(|cell| {
        if let Some(ref mut ui) = *cell.borrow_mut() {
            ui.tray = None;
            if let Some(ref mut child) = ui.ui_child {
                let _ = child.kill();
            }
        }
    });

    crate::log_info!("Wallper daemon exiting cleanly");
    Ok(())
}

fn build_snapshot(core: &AppCore) -> Snapshot {
    let config = core.config_snapshot();
    let state = core.state_snapshot();
    let next_change_in_secs = next_rotation_delay(
        &config.schedule,
        state.last_changed_at,
        Utc::now(),
        config.behavior.paused,
    )
    .map(|d| d.as_secs());
    let next_autosave_in_secs = core.next_autosave_in_secs();
    let prune_cooldown_in_secs = core.prune_cooldown_remaining().map(|d| d.as_secs().max(1));
    Snapshot {
        config,
        state,
        next_change_in_secs,
        next_autosave_in_secs,
        prune_cooldown_in_secs,
    }
}

fn handle_ipc_request(
    req: IpcRequest,
    core: &AppCore,
    scheduler: &SchedulerHandle,
    hwnd_raw: isize,
) -> IpcResponse {
    match req {
        IpcRequest::ShowSettings => {
            post_daemon_msg(hwnd_raw, WM_WALLPER_SHOW_UI);
            IpcResponse::Ok {
                snapshot: None,
                preview: None,
                message: Some("Opening settings".to_string()),
            }
        }
        IpcRequest::GetSnapshot => IpcResponse::Ok {
            snapshot: Some(build_snapshot(core)),
            preview: None,
            message: None,
        },
        IpcRequest::PreviewPrune(save_cfg) => IpcResponse::Ok {
            snapshot: None,
            preview: Some(core.preview_prune(&save_cfg)),
            message: None,
        },
        IpcRequest::UpdateConfig(new_cfg) => match core.update_config(new_cfg) {
            Ok((_cfg, _tray_changed, _startup_changed)) => {
                post_daemon_msg(hwnd_raw, WM_WALLPER_SYNC_TRAY);
                scheduler.wake();
                IpcResponse::Ok {
                    snapshot: Some(build_snapshot(core)),
                    preview: None,
                    message: Some("Settings saved".to_string()),
                }
            }
            Err(e) => IpcResponse::Error {
                message: format!("Failed saving settings: {e}"),
            },
        },
        IpcRequest::RotateNow => match core.rotate_now() {
            Ok(()) => {
                scheduler.wake();
                IpcResponse::Ok {
                    snapshot: Some(build_snapshot(core)),
                    preview: None,
                    message: Some("Wallpaper updated".to_string()),
                }
            }
            Err(e) => IpcResponse::Error {
                message: format!("{e}"),
            },
        },
        IpcRequest::SaveCurrent => match core.save_current_now() {
            Ok(paths) => IpcResponse::Ok {
                snapshot: Some(build_snapshot(core)),
                preview: None,
                message: Some(format!("Saved {} wallpaper(s)", paths.len())),
            },
            Err(e) => IpcResponse::Error {
                message: format!("{e}"),
            },
        },
        IpcRequest::TogglePause => match core.toggle_pause() {
            Ok(paused) => {
                post_daemon_msg(hwnd_raw, WM_WALLPER_SYNC_TRAY);
                scheduler.wake();
                IpcResponse::Ok {
                    snapshot: Some(build_snapshot(core)),
                    preview: None,
                    message: Some(if paused {
                        "Rotation paused".to_string()
                    } else {
                        "Rotation resumed".to_string()
                    }),
                }
            }
            Err(e) => IpcResponse::Error {
                message: format!("{e}"),
            },
        },
        IpcRequest::Quit => {
            scheduler.shutdown();
            post_daemon_msg(hwnd_raw, WM_WALLPER_QUIT);
            IpcResponse::Ok {
                snapshot: None,
                preview: None,
                message: Some("Shutting down".to_string()),
            }
        }
    }
}

fn post_daemon_msg(hwnd_raw: isize, msg: u32) {
    unsafe {
        let _ = PostMessageW(HWND(hwnd_raw as *mut _), msg, WPARAM(0), LPARAM(0));
    }
}

fn spawn_or_focus_ui(ui: &mut DaemonUiState) {
    // Check if an existing UI child process is still alive
    if let Some(ref mut child) = ui.ui_child {
        match child.try_wait() {
            Ok(None) => {
                // Still running — bring its window to foreground if found
                focus_existing_ui_window();
                return;
            }
            _ => {
                ui.ui_child = None;
            }
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        match Command::new(exe).arg("--ui").spawn() {
            Ok(child) => {
                ui.ui_child = Some(child);
            }
            Err(e) => {
                crate::log_error!("Failed spawning UI subprocess: {e:#}");
            }
        }
    }
}

fn focus_existing_ui_window() {
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE,
    };
    let title: Vec<u16> = "Wallper\0".encode_utf16().collect();
    unsafe {
        if let Ok(hwnd) = FindWindowW(PCWSTR::null(), PCWSTR(title.as_ptr())) {
            if !hwnd.0.is_null() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }
}

fn sync_tray(ui: &mut DaemonUiState) {
    let cfg = ui.core.config_snapshot();
    if cfg.behavior.show_tray_icon {
        if let Some(ref tray) = ui.tray {
            tray.set_paused(cfg.behavior.paused);
        } else {
            match TrayController::create(cfg.behavior.paused) {
                Ok(t) => ui.tray = Some(t),
                Err(e) => crate::log_error!("Failed recreating tray icon: {e:#}"),
            }
        }
    } else if ui.tray.is_some() {
        ui.tray = None;
    }
}

fn create_message_window() -> Result<HWND> {
    let class_name: Vec<u16> = "WallperDaemonMessageWindow\0".encode_utf16().collect();
    let hinstance = unsafe { GetModuleHandleW(None) }.context("GetModuleHandleW failed")?;

    let wc = WNDCLASSW {
        lpfnWndProc: Some(daemon_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };

    unsafe {
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(class_name.as_ptr()),
            WS_OVERLAPPED,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            0,
            0,
            None,
            None,
            hinstance,
            None,
        )
        .context("CreateWindowExW failed")?;
        Ok(hwnd)
    }
}

unsafe extern "system" fn daemon_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_POWERBROADCAST => {
            let evt = wparam.0 as u32;
            if evt == PBT_APMRESUMEAUTOMATIC || evt == PBT_APMRESUMESUSPEND {
                crate::log_info!("System resumed from sleep; waking scheduler");
                if let Some(sched) = SCHEDULER_FOR_WNDPROC.get() {
                    sched.wake();
                }
            }
            LRESULT(1)
        }
        WM_WALLPER_SHOW_UI => {
            DAEMON_UI.with(|cell| {
                if let Some(ref mut ui) = *cell.borrow_mut() {
                    spawn_or_focus_ui(ui);
                }
            });
            LRESULT(0)
        }
        WM_WALLPER_SYNC_TRAY => {
            DAEMON_UI.with(|cell| {
                if let Some(ref mut ui) = *cell.borrow_mut() {
                    sync_tray(ui);
                }
            });
            LRESULT(0)
        }
        WM_WALLPER_QUIT => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
