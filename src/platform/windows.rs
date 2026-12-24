use super::Platform;
use anyhow::{anyhow, Context, Result};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::core::{Interface, HSTRING, PCWSTR, PWSTR};
use windows::Storage::{IStorageFile, StorageFile};
use windows::System::UserProfile::LockScreen;
use windows::Win32::Foundation::{BOOL, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_SET_VALUE, REG_SZ,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Shell::{
    DesktopWallpaper, FileOpenDialog, IDesktopWallpaper, IFileOpenDialog, IShellItem,
    SHCreateItemFromParsingName, ShellExecuteW, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST,
    FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SystemParametersInfoW, SM_CXSCREEN, SM_CYSCREEN, SPIF_SENDCHANGE,
    SPIF_UPDATEINIFILE, SPI_SETDESKWALLPAPER, SW_SHOWNORMAL,
};

const STARTUP_REG_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const STARTUP_VALUE_NAME: &str = "Wallper";

pub struct WindowsPlatform;

fn to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

fn str_to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn canonical_windows_path(path: &Path) -> Result<PathBuf> {
    let abs = std::fs::canonicalize(path)
        .with_context(|| format!("Wallpaper file not found: {:?}", path))?;
    // Strip extended-length verbatim prefix \\?\ because Windows wallpaper & WinRT APIs expect normal paths
    let s = abs.to_string_lossy();
    if let Some(stripped) = s.strip_prefix(r"\\?\") {
        Ok(PathBuf::from(stripped))
    } else {
        Ok(abs)
    }
}

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn init() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self {
            should_uninit: hr.is_ok(),
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

impl Platform for WindowsPlatform {
    fn enable_dpi_awareness(&self) {
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
    }

    fn preferred_resolution(&self) -> (u32, u32) {
        let mut best: (u32, u32) = (0, 0);

        unsafe extern "system" fn enum_proc(
            monitor: HMONITOR,
            _hdc: HDC,
            _rect: *mut RECT,
            lparam: LPARAM,
        ) -> BOOL {
            let best_ptr = lparam.0 as *mut (u32, u32);
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(monitor, &mut info).as_bool() {
                let w = (info.rcMonitor.right - info.rcMonitor.left).max(0) as u32;
                let h = (info.rcMonitor.bottom - info.rcMonitor.top).max(0) as u32;
                let (bw, bh) = *best_ptr;
                if (w as u64 * h as u64) > (bw as u64 * bh as u64) {
                    *best_ptr = (w, h);
                }
            }
            BOOL(1)
        }

        unsafe {
            let _ = EnumDisplayMonitors(
                HDC::default(),
                None,
                Some(enum_proc),
                LPARAM(&mut best as *mut (u32, u32) as isize),
            );
        }

        if best.0 >= 800 && best.1 >= 600 {
            return best;
        }

        let w = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(1920) as u32;
        let h = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(1080) as u32;
        (w, h)
    }

    fn set_desktop_wallpaper(&self, path: &Path) -> Result<()> {
        let clean_path = canonical_windows_path(path)?;
        let wide = to_wide_null(clean_path.as_os_str());

        // Primary: IDesktopWallpaper COM interface (smooth native fade across monitors)
        let com_res: Result<()> = (|| {
            let _com = ComGuard::init();
            let dw: IDesktopWallpaper =
                unsafe { CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL) }
                    .context("CoCreateInstance(DesktopWallpaper) failed")?;
            unsafe { dw.SetWallpaper(PCWSTR::null(), PCWSTR(wide.as_ptr())) }
                .context("IDesktopWallpaper::SetWallpaper failed")?;
            Ok(())
        })();

        if com_res.is_ok() {
            return Ok(());
        }

        // Fallback: classic SystemParametersInfoW
        unsafe {
            SystemParametersInfoW(
                SPI_SETDESKWALLPAPER,
                0,
                Some(wide.as_ptr() as *mut _),
                SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
            )
            .context("SystemParametersInfoW(SPI_SETDESKWALLPAPER) failed")?;
        }

        Ok(())
    }

    fn set_lockscreen_wallpaper(&self, path: &Path) -> Result<()> {
        let clean_path = canonical_windows_path(path)?;
        let path_str = clean_path.to_string_lossy().into_owned();
        let hpath = HSTRING::from(&path_str);

        let storage_file = StorageFile::GetFileFromPathAsync(&hpath)
            .context("StorageFile::GetFileFromPathAsync failed to start")?
            .get()
            .with_context(|| format!("StorageFile::GetFileFromPathAsync failed for {path_str}"))?;

        let istorage: IStorageFile = storage_file
            .cast()
            .context("Failed casting StorageFile to IStorageFile")?;

        LockScreen::SetImageFileAsync(&istorage)
            .context("LockScreen::SetImageFileAsync failed to start")?
            .get()
            .context("LockScreen::SetImageFileAsync failed (lock screen may be locked by policy)")?;

        Ok(())
    }

    fn set_launch_on_startup(&self, enabled: bool) -> Result<()> {
        let subkey_wide = str_to_wide_null(STARTUP_REG_PATH);
        let value_wide = str_to_wide_null(STARTUP_VALUE_NAME);
        let mut hkey = HKEY::default();

        unsafe {
            let status = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey_wide.as_ptr()),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            );
            if status.is_err() {
                return Err(anyhow!(
                    "Failed to open HKCU\\{STARTUP_REG_PATH}: {:?}",
                    status
                ));
            }
        }

        let result = if enabled {
            let exe = std::env::current_exe().context("Could not determine current exe path")?;
            let cmd = format!("\"{}\" --background", exe.to_string_lossy());
            let cmd_wide = str_to_wide_null(&cmd);
            let bytes = unsafe {
                std::slice::from_raw_parts(cmd_wide.as_ptr() as *const u8, cmd_wide.len() * 2)
            };
            let status = unsafe {
                RegSetValueExW(
                    hkey,
                    PCWSTR(value_wide.as_ptr()),
                    0,
                    REG_SZ,
                    Some(bytes),
                )
            };
            if status.is_err() {
                Err(anyhow!("Failed setting startup registry value: {:?}", status))
            } else {
                Ok(())
            }
        } else {
            let status = unsafe { RegDeleteValueW(hkey, PCWSTR(value_wide.as_ptr())) };
            // Ignore ERROR_FILE_NOT_FOUND (2) when deleting an already-absent key
            if status.is_err() && status.0 != 2 {
                Err(anyhow!("Failed deleting startup registry value: {:?}", status))
            } else {
                Ok(())
            }
        };

        unsafe {
            let _ = RegCloseKey(hkey);
        }

        result
    }

    fn pick_folder(&self, initial_dir: Option<&Path>) -> Result<Option<PathBuf>> {
        let _com = ComGuard::init();
        let dialog: IFileOpenDialog =
            unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL) }
                .context("Failed to create FileOpenDialog")?;

        unsafe {
            let opts = dialog.GetOptions()?;
            dialog.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)?;
            let title = str_to_wide_null("Choose Wallpaper Save Folder");
            let _ = dialog.SetTitle(PCWSTR(title.as_ptr()));

            if let Some(dir) = initial_dir {
                if dir.exists() {
                    let wide = to_wide_null(dir.as_os_str());
                    if let Ok(item) =
                        SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide.as_ptr()), None)
                    {
                        let _ = dialog.SetFolder(&item);
                    }
                }
            }

            if dialog.Show(None).is_err() {
                return Ok(None);
            }

            let result_item = dialog.GetResult()?;
            let display_name: PWSTR = result_item.GetDisplayName(SIGDN_FILESYSPATH)?;
            let selected = display_name.to_string().ok().map(PathBuf::from);
            CoTaskMemFree(Some(display_name.0 as *const _));
            Ok(selected)
        }
    }

    fn open_in_shell(&self, target: &str) -> Result<()> {
        let op = str_to_wide_null("open");
        let file = str_to_wide_null(target);
        unsafe {
            ShellExecuteW(
                None,
                PCWSTR(op.as_ptr()),
                PCWSTR(file.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
        }
        Ok(())
    }
}
