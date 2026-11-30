<div align="center">

<img src="assets/app_icon.png" alt="MouseBatteryTaskbar Icon" width="96" height="96" />

# MouseBatteryTaskbar

**A tiny (~560 KB, ~3 MB RAM), zero-dependency native Rust system tray battery monitor & quick-control flyout for wireless HID mice.**

[![Latest Release](https://img.shields.io/github/v/release/ahmadzamir1403/mouse-battery-taskbar?color=10b981&style=flat-square)](https://github.com/ahmadzamir1403/mouse-battery-taskbar/releases/latest)
[![Rust](https://img.shields.io/badge/Rust-Zero%20Crates-f97316?style=flat-square)](https://www.rust-lang.org/)
[![RAM](https://img.shields.io/badge/RAM-~3%20MB-10b981?style=flat-square)](#)
[![License: MIT](https://img.shields.io/badge/License-MIT-3b82f6?style=flat-square)](LICENSE)

[Download Latest `.exe`](https://github.com/ahmadzamir1403/mouse-battery-taskbar/releases/latest) · [Features](#features) · [Building From Source](#building-from-source)

</div>

---

## Preview

<div align="center">

<img src="assets/preview_tray.png" alt="System Tray Icon States" width="680" />

<br/><br/>

<img src="assets/preview_flyout.png" alt="MouseBatteryTaskbar Flyout UI" width="380" />

</div>

---

## Features
- **Native System Tray Indicator**: Sits natively in the taskbar notification area (auto-promoted next to the system tray arrow) with two pixel-crisp styles (**Number + Bar** or **Battery Icon**), an optional dark-glass backdrop for clear/transparent taskbars, and a vivid emerald rim + lightning bolt while charging.
- **Anti-Bounce & Voltage-Calibrated Readings**: Prevents upward `%` bouncing from wireless load sag, measures the real USB charging voltage jump to smooth charging percentages, and caches the last known reading while the mouse sleeps.
- **Smart Estimate Timer & 24-Hour Graph**: Adaptive time-remaining / time-to-full estimator that learns your real drain rate over time, "time since full charge" tracking, and an anti-aliased 24-hour battery history sparkline.
- **Onboard Hardware Controls**: 1-click DPI stage switching, custom DPI editing (`50–26,000` in 50 DPI steps via buttons or scroll wheel), and hardware polling-rate switching (`1K / 2K / 4K / 8K` on 8K receivers; `125 / 250 / 500 / 1K` on 1K receivers).
- **Automatic Multi-Mouse Switching**: Instant USB plug/unplug detection (`WM_DEVICECHANGE`) plus zero-RF receiver online checks so picking up a second wireless mouse switches automatically.
- **Native Battery Alerts**: Configurable low-battery threshold (`15% / 20% / 25% / 30%`), critical `10%` warning, and `100%` fully-charged alert with anti-spam hysteresis.
- **Anti-Cheat-Friendly Architecture**:
  - Standard user-mode (`asInvoker`), zero kernel drivers, zero external crates
  - Zero global input hooks, zero `SendInput`, zero process/memory access, zero screen capture
  - Zero persistent always-on-top overlays (`WS_EX_TOPMOST` is stripped whenever the flyout is closed)
  - Briefly opens only the 17-byte `UsagePage 0xFF02` vendor telemetry interface (`VID 0x373B` / `0x3554`), never the mouse pointer interface (`0x0001:0x0002`)
- **Built-In Diagnostic Log**: Rotating `%LocalAppData%\MouseBatteryTaskbar\app.log` accessible via right-click → **Open Diagnostic Log**.
- **Lightweight Update Checker**: Quietly checks GitHub Releases on startup (or via right-click → **Check for Updates**) and displays an in-flyout banner linking straight to the latest release — never silently downloads or modifies executables.

## Download & Updating
Download the standalone `MouseBatteryTaskbar.exe` from the [Releases](https://github.com/ahmadzamir1403/mouse-battery-taskbar/releases/latest) page and double-click to run (no installer needed). Because all settings and battery history live in `%LocalAppData%\MouseBatteryTaskbar\`, updating is just replacing the `.exe` and opening it.

## Building From Source

Requires Rust (`x86_64-pc-windows-gnu` or `x86_64-pc-windows-msvc`). No external Cargo crates or resource compiler tools are needed — `build.rs` embeds `assets/app_icon.ico` and the Per-Monitor V2 DPI manifest directly into the executable.

```powershell
cargo build --release
```

The standalone executable is generated at:

```text
target\release\MouseBatteryTaskbar.exe
```

## Configuration & Logs
All local state is stored under `%LocalAppData%\MouseBatteryTaskbar\`:
- `settings.cfg` — Preferences, cached reading, and learned drain rate
- `history.csv` — Rolling 24–48 hour battery history for the sparkline
- `app.log` — Rotating troubleshooting log (also openable via right-click → **Open Diagnostic Log**)

## License
MIT
