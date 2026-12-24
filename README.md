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
- **Time left & 24h graph** — Each mouse has its own graph and learns its drain rate at each polling speed.
- **DPI & polling rate** — Switch presets, set custom DPI, and pick `1K–8K` polling.
- **Low & full alerts** — Notifies you when battery runs low or hits `100%`.
- **Auto-switches mice** — Auto follows supported mice as they come online. Select a saved mouse to see its last reading.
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

### Mouse profiles

Use **Auto** when connecting a new mouse. A successful battery reading creates a profile. The **Mouse** tab has DPI, polling and the low battery threshold. **Settings** has the selected mouse's alerts, plus taskbar appearance and Windows startup for the whole app.

If a cable or spare receiver appears separately, select that connection while it's online. Right-click the tray icon and choose **Connection → Link to** the saved mouse. Linking a standalone profile combines its graph with the saved history. **Use separate profile** starts a fresh graph for that connection.

### Battery estimates

- **Charging** uses your last wireless reading to limit USB jumps. The estimate allows more time per percentage point above 80% and again above 90%. The firmware reading is always the upper limit while charging.
- **Time to full** needs at least three consistent full charges from similar starting levels. The countdown follows elapsed time. **Calculating...** means the app lacks reliable data or the predicted finish time has passed.
- **After unplugging**, the app waits two minutes and looks for three stable readings over at least another minute before learning from a partial charge. The displayed level adjusts gradually. Low battery warnings take priority.
- **Time left** uses multiple measured discharge intervals for that mouse and polling rate. Long gaps, charging and polling changes interrupt the measurement.

Each mouse learns independently. On upgrade, identifiable local log readings from the past 30 days can seed the estimates. A single old rate is discarded. Readings stay on the PC.

### Compatibility

The app supports compatible 17-byte vendor HID battery reports from USB vendors `373B` and `3554`. Battery steps depend on the firmware. A receiver without a unique serial can appear as a new connection after a USB port change. Mice that look identical to Windows through a single receiver cannot be distinguished.

### How to Update
When a new version comes out, an **Update available** button will appear in the popup. Click it to download the new `MouseBatteryTaskbar.exe`, replace your old file, and double-click it — your profiles stay on this PC. On the first upgrade from 2.1, the app recovers graph points it can match to device logs and leaves the original settings and history files intact.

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
