<div align="center">

<img src="assets/app_icon.png" alt="" width="80" height="80" />

# Mouse Battery Taskbar

See your wireless mouse’s battery percentage next to the Windows clock.<br />
Click it to see how much time you have left and when to plug in.

**[Download for Windows](https://github.com/ahmadzamir1403/mouse-battery-taskbar/releases/latest/download/MouseBatteryTaskbar.exe)** · [What’s new](https://github.com/ahmadzamir1403/mouse-battery-taskbar/releases/latest)

<img src="assets/preview_flyout.png" alt="A mouse at 75% with 5 to 7 hours left, a 24-hour battery graph, and alerts set for 20% and 100%" width="360" />

</div>

## Get started

1. Save **MouseBatteryTaskbar.exe** to your Desktop and double-click it. There’s nothing to install.
2. Turn on your mouse and connect its receiver. Click the battery icon next to the clock. If it’s hidden, click the **^** arrow and drag the icon onto the taskbar.
3. Under **Mouse**, choose when to get a low battery warning. Under **Settings**, turn on **Battery alerts** to get a reminder when the battery is low or fully charged.

You can also choose a number or a battery icon, change mouse sensitivity, and turn on **Start with Windows**.

## What the numbers mean

| What you see | What it means |
| --- | --- |
| **Learning** | Keep using your mouse as usual. The app needs more readings before it can estimate the time left. |
| **5–7h left** | Expect about 5 to 7 hours of active use. The app skips long breaks when you aren’t using the mouse. |
| **~6h left** | Recent estimates have been consistent enough to show one number. |
| **~91%** | The **~** means “about.” The app is estimating the charge while the mouse’s reading catches up. |
| **Battery settling** | The app is checking the battery for a few minutes after you unplug it. |
| **Finishing...** | Charging is taking a little longer than expected. The mouse hasn’t reported a full charge yet. |

Each mouse gets its own 24-hour graph. The app learns from everyday use. You don’t need to drain the battery to teach the app. Your battery history stays on your PC.

## Will it work with my mouse?

The **ATK X1 PRO** and **ATK A9 Air** have been tested. Other wireless mice may work too. Choose **Auto** and click **Refresh** while your mouse is awake. If a percentage appears, the app can read your battery.

### Using more than one mouse

Leave **Auto** selected to follow mice as they connect. Click a mouse’s name to see its last reading and graph.

If one mouse appears twice after you plug in a cable or switch receivers, select the new entry while it’s connected. Right-click the taskbar icon, open **Connection**, and choose **Link to** followed by the mouse’s name. Choose **Use separate profile** to give that connection its own graph again.

If Windows sees two mice on a shared receiver as the same device, the app can’t tell them apart.

## Update the app

Right-click the taskbar icon and choose **Check for Updates**. Download the new **MouseBatteryTaskbar.exe**, click **Quit** in the old app, then replace the old file and open the new one. Your settings and graphs carry over.

[License](LICENSE) · [Build the app yourself](BUILD.md)
