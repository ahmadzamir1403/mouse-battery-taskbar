# Build the app yourself

If you just want to use the app, [download it for Windows](https://github.com/ahmadzamir1403/mouse-battery-taskbar/releases/latest/download/MouseBatteryTaskbar.exe).

To build your own copy, install [Rust](https://rustup.rs/) on 64-bit Windows. Open PowerShell in the folder that contains `Cargo.toml` and run the following command.

```powershell
cargo build --release
```

You’ll find the app at `target\release\MouseBatteryTaskbar.exe`.

To run the checks, use `cargo test`.
