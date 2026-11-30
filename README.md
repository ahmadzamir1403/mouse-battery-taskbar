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

- **Battery right in your taskbar** — Shows your mouse battery next to the taskbar arrow, with two icon styles (**Number + Bar** or **Battery Icon**) and an optional dark backdrop so it stays easy to read even on a clear taskbar.
- **Clear charging look** — Lights up with a green border and lightning bolt while charging, and smooths out sudden battery jumps when plugging in or unplugging.
- **Time left & 24-hour graph** — Shows an estimate of how much battery time you have left (or how long until full), how long since your last full charge, and a simple 24-hour battery graph.
- **Quick DPI & polling-rate controls** — Switch DPI presets, adjust to a custom DPI with the buttons or your scroll wheel, and change polling rates (`1K / 2K / 4K / 8K`) right from the popup.
- **Switches mice automatically** — Plug in a charging cable or pick up another compatible wireless mouse and the app switches over on its own.
- **Battery notifications** — Pick your own low-battery alert level (`15%`, `20%`, `25%`, or `30%`) and get notified when your mouse hits `100%` so you can unplug.
- **Tiny & game-friendly** — Uses only ~3 MB of memory, does not draw overlays over your games, and never interferes with mouse movement or games.
- **Update alerts** — Automatically lets you know inside the menu whenever a newer version is released.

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
