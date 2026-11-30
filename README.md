<div align="center">

<img src="assets/app_icon.png" alt="MouseBatteryTaskbar Icon" width="96" height="96" />

# MouseBatteryTaskbar

**A tiny, lightweight taskbar battery indicator and quick-control menu for wireless gaming mice.**

[![Download Latest](https://img.shields.io/github/v/release/ahmadzamir1403/mouse-battery-taskbar?label=Download&color=10b981&style=flat-square)](https://github.com/ahmadzamir1403/mouse-battery-taskbar/releases/latest)
[![Memory](https://img.shields.io/badge/Memory-~3%20MB-10b981?style=flat-square)](#)
[![License: MIT](https://img.shields.io/badge/License-MIT-3b82f6?style=flat-square)](LICENSE)

[Download Latest Version](https://github.com/ahmadzamir1403/mouse-battery-taskbar/releases/latest) · [How to Use](#how-to-use) · [Features](#features)

</div>

---

## Preview

<div align="center">

<img src="assets/preview_tray.png" alt="Taskbar Icon States" width="680" />

<br/><br/>

<img src="assets/preview_flyout.png" alt="MouseBatteryTaskbar Menu" width="380" />

</div>

---

## Features

- **Live battery in your taskbar** — Clear to read, even on a transparent taskbar.
- **Charging indicator** — Green border and lightning bolt while plugged in.
- **Time left & 24h graph** — Estimates battery life and tracks your daily usage.
- **DPI & polling rate** — Switch presets, set custom DPI, and pick `1K–8K` polling.
- **Low & full alerts** — Notifies you when battery runs low or hits `100%`.
- **Auto-switches mice** — Plug in or pick up another mouse and it updates automatically.
- **Tiny & game-friendly** — Uses ~3 MB of memory with no overlays over your games.
- **Update alerts** — Lets you know inside the menu when a new version is out.

---

## How to Use

1. Download **`MouseBatteryTaskbar.exe`** from the [Releases](https://github.com/ahmadzamir1403/mouse-battery-taskbar/releases/latest) page.
2. Put it anywhere you like (such as your Desktop) and double-click to run — no installer needed.
3. **First time:** If Windows hides the icon inside the `^` arrow on your taskbar, click `^` and drag the icon out onto the taskbar once so it stays visible.

- **Left-click** the taskbar icon to open the battery & settings popup.
- **Right-click** the icon for quick actions, checking for updates, or opening the troubleshooting log.
- Turn on **Start with Windows** in the popup so it runs automatically when you turn on your PC.

### How to Update
When a new version comes out, an **Update available** button will appear in the popup. Click it to download the new `MouseBatteryTaskbar.exe`, replace your old file, and double-click it — all your settings and battery history stay saved automatically.

---

<details>
<summary><strong>For developers: Building from source</strong></summary>

Requires Rust on Windows (`x86_64-pc-windows-gnu` or `x86_64-pc-windows-msvc`). No external crates are required:

```powershell
cargo build --release
```

The executable will be created at `target\release\MouseBatteryTaskbar.exe`.

</details>

## License
MIT
