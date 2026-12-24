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

- **Charging** learns a separate speed below and above 90% for each mouse. A time range needs three consistent full charges from similar starting levels. **Finishing...** means the predicted time has just passed.
- **Estimated percentage** appears with a tilde, such as **~91%**, in the popup and tooltip. A frozen USB reading can be exceeded only after five comparable predictions average at most three percentage points of error. Mice reporting voltage must also show a rise of more than 20 mV. Estimates stop at 99%.
- **Battery settling** waits two minutes after unplugging, then checks for three stable readings spanning at least one minute. An online receiver can finish this check in the background for up to ten minutes. A first 100% reading after unplugging cannot establish when charging finished.
- **Time left** estimates active use at the current polling rate. The app learns ten battery-level bands and skips long gaps. If the battery level holds during sleep, the measured time before sleep still counts.
- **Learning** means there is too little reliable information. Ranges reflect observed variation. A single time estimate needs at least five predictions averaging at most 10% relative error. For discharge, the app tests 15-point drops and requires coverage of at least half the remaining battery range.

The tray, popup, alerts and 24-hour graph share one percentage. The app learns locally from normal use. Upgrading replays up to 30 days of identifiable local readings once. Battery percentages are estimates based on mouse telemetry.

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
