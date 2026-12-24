# Wallper

An ultra-lightweight, zero-clutter wallpaper changer written in Rust for Windows 10/11.

## Features
- **Minimal resource footprint**: Background daemon runs a lightweight native Win32 loop with no GUI or WebView loaded in memory; the Settings UI spawns on demand (`--ui`) and exits cleanly when closed so 100% of UI memory is reclaimed.
- **Multiple online sources (randomly rotated)**:
  - **Unsplash** (official API with free Access Key; supports all categories & tags)
  - **Wallhaven** (zero-key SFW wallpapers; supports all categories & tags)
  - **Wikimedia Commons** (zero-key high-res open-license photography; supports all categories & tags)
  - **Picsum (Unsplash Archive)** & **Bing Daily** (optional zero-key curated photography; clearly marked in the UI as ignoring categories/tags)
  - **Local Folder** (read-only random selection from any folder on your PC; files are never modified or deleted)
- **Auto-save & anti-bloat cleanup**: Optionally auto-save displayed wallpapers to any chosen folder (with a configurable minimum active duration, default 5 minutes), plus optional auto-deletion of the oldest saved wallpapers by age (default 30 days) and/or maximum file count (default 50 images)—guaranteed never to delete files from your Local Folder source.
- **Multi-category selection**: Select one or more built-in categories (`Wallpapers`, `Nature`, `Abstract & Textures`, `Minimal`, `Architecture`, `3D Renders`, `Travel`, `Street`, `Animals`, `Film`, `Space`, `Dark & Moody`) plus custom keyword tags—Wallper randomly picks from your selection.
- **Flexible scheduling**: Every *N* minutes, every *N* hours, daily at a specific time (with automatic catch-up after sleep/hibernate), manual only, plus optional change on Windows startup.
- **Desktop & Lock Screen**: Apply the same image to both, independent random images, desktop only, or lock screen only (zero admin rights required).
- **Optional auto-save with active-duration filter**: Toggle automatic saving of displayed wallpapers to any chosen folder (default: `Pictures\Wallper`), optionally waiting until a wallpaper has stayed active for at least *N* minutes (default: 5 minutes) so quickly skipped images don't clutter your folder.
- **Optional system tray & startup**: Launch on Windows startup (`HKCU\...\Run`), hide or show the tray icon at any time—re-launching `wallper.exe` always opens Settings even when the tray icon is hidden.

## CLI Shortcuts
```powershell
wallper.exe              # Start daemon (or open Settings if already running)
wallper.exe --background # Start daemon silently (used by Windows startup)
wallper.exe next         # Rotate wallpaper immediately
wallper.exe save         # Save active wallpaper(s) to your save folder
wallper.exe toggle-pause # Pause or resume scheduled rotation
wallper.exe settings     # Open Settings window
wallper.exe quit         # Stop background daemon cleanly
```

## Build
```powershell
cargo build --release
```
The standalone executable is output to `target\release\wallper.exe`.
