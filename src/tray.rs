use anyhow::{Context, Result};
use tray_icon::menu::{Menu, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

pub const MENU_NEXT: &str = "wallper_next";
pub const MENU_SAVE: &str = "wallper_save";
pub const MENU_PAUSE: &str = "wallper_pause";
pub const MENU_SETTINGS: &str = "wallper_settings";
pub const MENU_QUIT: &str = "wallper_quit";

pub struct TrayController {
    _tray: TrayIcon,
    pause_item: MenuItem,
}

impl TrayController {
    pub fn create(paused: bool) -> Result<Self> {
        let next_item = MenuItem::with_id(MenuId::new(MENU_NEXT), "Next Wallpaper", true, None);
        let save_item =
            MenuItem::with_id(MenuId::new(MENU_SAVE), "Save Current Wallpaper", true, None);
        let pause_item = MenuItem::with_id(
            MenuId::new(MENU_PAUSE),
            if paused {
                "Resume Rotation"
            } else {
                "Pause Rotation"
            },
            true,
            None,
        );
        let sep1 = PredefinedMenuItem::separator();
        let settings_item =
            MenuItem::with_id(MenuId::new(MENU_SETTINGS), "Settings…", true, None);
        let quit_item = MenuItem::with_id(MenuId::new(MENU_QUIT), "Quit Wallper", true, None);

        let menu = Menu::new();
        menu.append(&next_item)?;
        menu.append(&save_item)?;
        menu.append(&pause_item)?;
        menu.append(&sep1)?;
        menu.append(&settings_item)?;
        menu.append(&quit_item)?;

        let icon = build_minimal_icon()?;
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Wallper — Wallpaper Changer")
            .with_icon(icon)
            .build()
            .context("Failed creating system tray icon")?;

        Ok(Self {
            _tray: tray,
            pause_item,
        })
    }

    pub fn set_paused(&self, paused: bool) {
        self.pause_item.set_text(if paused {
            "Resume Rotation"
        } else {
            "Pause Rotation"
        });
    }
}

/// Generates a crisp 32x32 minimal rounded landscape-frame icon in pure Rust (zero external files).
pub fn build_minimal_icon_rgba() -> (Vec<u8>, u32, u32) {
    let size = 32usize;
    let mut rgba = vec![0u8; size * size * 4];

    let set_px = |buf: &mut [u8], x: usize, y: usize, r: u8, g: u8, b: u8, a: u8| {
        if x < size && y < size {
            let idx = (y * size + x) * 4;
            buf[idx] = r;
            buf[idx + 1] = g;
            buf[idx + 2] = b;
            buf[idx + 3] = a;
        }
    };

    for y in 0..size {
        for x in 0..size {
            // Rounded square outer card (margin 2px, corner radius 6px)
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let cx = (fx - 16.0).abs();
            let cy = (fy - 16.0).abs();
            let half = 13.5;
            let rad = 5.5;
            let qx = (cx - (half - rad)).max(0.0);
            let qy = (cy - (half - rad)).max(0.0);
            let dist = (qx * qx + qy * qy).sqrt() - rad;

            if dist <= 0.0 {
                // Deep slate-blue gradient sky
                let t = (y as f32 / size as f32).clamp(0.0, 1.0);
                let mut r = (28.0 + t * 22.0) as u8;
                let mut g = (108.0 + t * 44.0) as u8;
                let mut b = (212.0 - t * 32.0) as u8;

                // Minimalist sun dot (top-right)
                let sdx = fx - 22.0;
                let sdy = fy - 10.5;
                if sdx * sdx + sdy * sdy <= 3.1 * 3.1 {
                    r = 250;
                    g = 242;
                    b = 205;
                }

                // Back mountain ridge
                let m2 = 23.0 - (10.0 - (fx - 20.5).abs() * 0.85).max(0.0);
                if fy >= m2 {
                    r = 24;
                    g = 52;
                    b = 94;
                }

                // Front mountain ridge
                let m1 = 25.0 - (12.5 - (fx - 11.5).abs() * 0.95).max(0.0);
                if fy >= m1 {
                    r = 16;
                    g = 32;
                    b = 62;
                }

                // Crisp subtle border highlight
                if dist > -1.3 {
                    r = 235;
                    g = 244;
                    b = 255;
                }

                set_px(&mut rgba, x, y, r, g, b, 255);
            }
        }
    }

    (rgba, size as u32, size as u32)
}

fn build_minimal_icon() -> Result<Icon> {
    let (rgba, w, h) = build_minimal_icon_rgba();
    Icon::from_rgba(rgba, w, h).context("Failed building tray icon RGBA")
}
