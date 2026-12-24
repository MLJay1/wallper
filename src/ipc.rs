use crate::config::{AppState, Config, SaveConfig};
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::thread;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{FlushFileBuffers, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::System::Threading::CreateMutexW;

pub const PIPE_NAME: &str = r"\\.\pipe\wallper-ipc-v1";
const MUTEX_NAME: &str = r"Local\Wallper_SingleInstance_v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", content = "data", rename_all = "snake_case")]
pub enum IpcRequest {
    ShowSettings,
    GetSnapshot,
    UpdateConfig(Config),
    PreviewPrune(SaveConfig),
    RotateNow,
    SaveCurrent,
    TogglePause,
    Quit,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrunePreview {
    pub total_files: usize,
    pub would_delete: usize,
    pub blocked_by_local_overlap: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub config: Config,
    pub state: AppState,
    pub next_change_in_secs: Option<u64>,
    pub next_autosave_in_secs: Option<u64>,
    #[serde(default)]
    pub prune_cooldown_in_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum IpcResponse {
    Ok {
        snapshot: Option<Snapshot>,
        #[serde(default)]
        preview: Option<PrunePreview>,
        message: Option<String>,
    },
    Error {
        message: String,
    },
}

pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl SingleInstanceGuard {
    /// Returns `Ok(Some(guard))` if this process is the sole daemon instance,
    /// or `Ok(None)` if another daemon is already running.
    pub fn try_acquire() -> Result<Option<Self>> {
        let wide: Vec<u16> = MUTEX_NAME.encode_utf16().chain(std::iter::once(0)).collect();
        let handle = unsafe { CreateMutexW(None, false, PCWSTR(wide.as_ptr())) }
            .context("CreateMutexW failed")?;
        let last_err = unsafe { GetLastError() };
        if last_err == ERROR_ALREADY_EXISTS {
            unsafe {
                let _ = CloseHandle(handle);
            }
            return Ok(None);
        }
        Ok(Some(Self { handle }))
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

pub fn send_request(req: &IpcRequest) -> Result<IpcResponse> {
    let mut pipe = OpenOptions::new()
        .read(true)
        .write(true)
        .open(PIPE_NAME)
        .context("Could not connect to running Wallper daemon")?;

    let mut line = serde_json::to_string(req)?;
    line.push('\n');
    pipe.write_all(line.as_bytes())?;
    pipe.flush()?;

    let mut reader = BufReader::new(pipe);
    let mut resp_line = String::new();
    reader.read_line(&mut resp_line)?;
    if resp_line.trim().is_empty() {
        return Err(anyhow!("Empty IPC response from daemon"));
    }
    let resp: IpcResponse =
        serde_json::from_str(resp_line.trim()).context("Invalid IPC JSON response")?;
    Ok(resp)
}

pub fn spawn_ipc_server<F>(handler: F)
where
    F: Fn(IpcRequest) -> IpcResponse + Send + Sync + 'static,
{
    let handler = std::sync::Arc::new(handler);
    let wide_pipe: Vec<u16> = PIPE_NAME.encode_utf16().chain(std::iter::once(0)).collect();

    thread::Builder::new()
        .name("wallper-ipc".to_string())
        .spawn(move || loop {
            let pipe_handle = unsafe {
                CreateNamedPipeW(
                    PCWSTR(wide_pipe.as_ptr()),
                    PIPE_ACCESS_DUPLEX,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                    PIPE_UNLIMITED_INSTANCES,
                    64 * 1024,
                    64 * 1024,
                    0,
                    None,
                )
            };

            if pipe_handle == INVALID_HANDLE_VALUE {
                crate::log_error!("CreateNamedPipeW failed");
                thread::sleep(std::time::Duration::from_millis(250));
                continue;
            }

            let connected = unsafe { ConnectNamedPipe(pipe_handle, None) };
            // ERROR_PIPE_CONNECTED (535) means the client connected before ConnectNamedPipe was called
            if connected.is_err() {
                let err = unsafe { GetLastError() };
                if err.0 != 535 {
                    unsafe {
                        let _ = CloseHandle(pipe_handle);
                    }
                    continue;
                }
            }

            let raw_ptr = pipe_handle.0 as usize;
            let handler_clone = handler.clone();
            thread::spawn(move || {
                let handle = HANDLE(raw_ptr as *mut _);
                handle_client_pipe(handle, &*handler_clone);
            });
        })
        .expect("Failed to spawn IPC server thread");
}

fn handle_client_pipe<F>(handle: HANDLE, handler: &F)
where
    F: Fn(IpcRequest) -> IpcResponse,
{
    let file = unsafe { std::fs::File::from_raw_handle(handle.0 as RawHandle) };
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    if reader.read_line(&mut line).is_ok() && !line.trim().is_empty() {
        let resp = match serde_json::from_str::<IpcRequest>(line.trim()) {
            Ok(req) => handler(req),
            Err(e) => IpcResponse::Error {
                message: format!("Invalid IPC request: {e}"),
            },
        };
        if let Ok(mut out) = serde_json::to_string(&resp) {
            out.push('\n');
            let file_mut = reader.get_mut();
            let _ = file_mut.write_all(out.as_bytes());
            let _ = file_mut.flush();
        }
    }

    unsafe {
        let _ = FlushFileBuffers(handle);
        let _ = DisconnectNamedPipe(handle);
    }
    // `file` dropped here, closing the handle cleanly
}
