//! Native Rust Windows 11 System Tray Mouse Battery Indicator
//!
//! Architecture highlights:
//! - Real Windows 11 system tray icon (`Shell_NotifyIconW`) placed natively to the RIGHT
//!   of the "^" arrow (auto-promoted out of overflow, zero overlap, 100% native taskbar
//!   auto-hide animation fluidity).
//! - 100% anti-cheat safe (zero hooks, zero process scanning, zero `SendInput`, zero
//!   game-covering overlays; HID polling touches only vendor UsagePage 0xFF02 briefly).
//! - Live battery %, voltage, polling rate & DPI, per-mouse profiles, 24h
//!   sparkline history, "since last full charge" timer, custom low-battery threshold
//!   notifications, and 100% "Fully Charged" alert.

#![windows_subsystem = "windows"]

mod charging;
mod flyout;
mod gfx;
mod hid_mouse;
mod history;
mod logger;
mod profiles;
mod settings;
mod tray_icon;
mod updater;
mod win32;

use std::ptr;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use flyout::{FlyoutAction, FlyoutState};
use gfx::GdipGuard;
use hid_mouse::{
    check_dongle_online, enumerate_devices, get_idle_seconds, now_epoch_secs, query_device,
    set_dpi_stage, set_polling_hz, set_stage_dpi_value, BatteryReading, DetectedDevice,
};
use logger::{log_line, open_log_file};
use profiles::{ProfileStore, Routes};
use settings::{
    is_light_taskbar, is_startup_enabled, promote_own_tray_icon, set_startup_enabled, AppSettings,
};
use tray_icon::{create_battery_hicon, TrayIconStyle};
use updater::{
    check_latest_release, open_url_in_browser, releases_page_url, UpdateInfo, CURRENT_VERSION,
};
use win32::*;

const HOST_CLASS: &str = "MouseBatteryRustHost";
const TRAY_ICON_ID: u32 = 1;
const WM_TRAY_CALLBACK: u32 = WM_APP + 1;
const WM_POLL_RESULT: u32 = WM_APP + 2;
const WM_UPDATE_RESULT: u32 = WM_APP + 3;
const THEME_TIMER_ID: usize = 101;
const PROMOTE_TIMER_ID: usize = 102;
const DEVCHANGE_TIMER_ID: usize = 103;

const CMD_REFRESH: usize = 1001;
const CMD_STYLE_NUM: usize = 1002;
const CMD_STYLE_BAT: usize = 1003;
const CMD_BACKDROP: usize = 1004;
const CMD_COLOR: usize = 1005;
const CMD_ALERTS: usize = 1006;
const CMD_TEST_ALERT: usize = 1007;
const CMD_OPEN_LOG: usize = 1008;
const CMD_CHECK_UPDATE: usize = 1009;
const CMD_STARTUP: usize = 1010;
const CMD_QUIT: usize = 1011;

struct PollPacket {
    routes: Routes,
    devices: Vec<DetectedDevice>,
    live: Option<BatteryReading>,
    discovered: Vec<BatteryReading>,
    background: Vec<BatteryReading>,
    foreground_poll: bool,
}

struct UpdateCheckPacket {
    manual: bool,
    info: Option<UpdateInfo>,
}

struct AppState {
    host_hwnd: HWND,
    taskbar_created_msg: u32,
    tray_added: bool,
    current_hicon: HICON,
    settings: AppSettings,
    reading: Option<BatteryReading>,
    devices: Vec<DetectedDevice>,
    profiles: ProfileStore,
    routes: Arc<Mutex<Routes>>,
    is_light: bool,
    flyout: Box<FlyoutState>,
    pending_poll: Arc<Mutex<Option<PollPacket>>>,
    pending_update: Arc<Mutex<Option<UpdateCheckPacket>>>,
    latest_update: Option<UpdateInfo>,
    force_poll_flag: Arc<Mutex<bool>>,
    stop_flag: Arc<Mutex<bool>>,
    promote_attempts: u8,
}

static mut APP_PTR: *mut AppState = ptr::null_mut();

fn main() {
    unsafe {
        if SetProcessDpiAwarenessContext(-4isize) == 0 {
            SetProcessDPIAware();
        }
    }

    let _gdip = GdipGuard::init();

    // Politely replace any previous instance via our own message window class
    close_existing_instance();

    let hinst = unsafe { GetModuleHandleW(ptr::null()) };
    let settings = AppSettings::load();
    let profiles = ProfileStore::load(&AppSettings::dir_path(), &settings, now_epoch_secs());
    let cached_reading = profiles.current().cached();
    let routes = Arc::new(Mutex::new(profiles.routes()));
    profiles.save();
    log_line(
        "BOOT",
        &format!(
            "MouseBatteryTaskbar v{} started (profiles={}, current={}, history={})",
            CURRENT_VERSION,
            profiles.mice.len(),
            profiles.current().name,
            profiles.current().history.points.len()
        ),
    );

    unsafe {
        let cls = wide(HOST_CLASS);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(host_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: ptr::null_mut(),
            hCursor: ptr::null_mut(),
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: cls.as_ptr(),
            hIconSm: ptr::null_mut(),
        };
        RegisterClassExW(&wc);

        let title = wide("MouseBatteryHost");
        let host_hwnd = CreateWindowExW(
            0,
            cls.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            hinst,
            ptr::null_mut(),
        );
        if host_hwnd.is_null() {
            return;
        }

        let flyout = FlyoutState::create(hinst, flyout_wnd_proc, &settings, handle_flyout_action);
        let taskbar_created_msg = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());

        let pending_poll = Arc::new(Mutex::new(None));
        let pending_update = Arc::new(Mutex::new(None));
        let force_poll_flag = Arc::new(Mutex::new(true));
        let stop_flag = Arc::new(Mutex::new(false));

        let mut app = Box::new(AppState {
            host_hwnd,
            taskbar_created_msg,
            tray_added: false,
            current_hicon: ptr::null_mut(),
            settings,
            reading: cached_reading,
            devices: Vec::new(),
            profiles,
            routes: Arc::clone(&routes),
            is_light: is_light_taskbar(),
            flyout,
            pending_poll: Arc::clone(&pending_poll),
            pending_update: Arc::clone(&pending_update),
            latest_update: None,
            force_poll_flag: Arc::clone(&force_poll_flag),
            stop_flag: Arc::clone(&stop_flag),
            promote_attempts: 0,
        });

        APP_PTR = app.as_mut() as *mut AppState;

        app.add_or_update_tray_icon();
        SetTimer(host_hwnd, PROMOTE_TIMER_ID, 400, ptr::null());
        SetTimer(host_hwnd, THEME_TIMER_ID, 2000, ptr::null());

        // Silent one-shot GitHub Releases version check shortly after startup
        app.spawn_update_check(false, 8);

        // Background HID battery polling thread with optimal adaptive cadence
        let hwnd_raw = host_hwnd as usize;
        thread::spawn(move || {
            let mut last_success = Instant::now() - Duration::from_secs(600);
            let mut last_online_check = Instant::now() - Duration::from_secs(30);
            let mut last_background = Instant::now() - Duration::from_secs(30);
            let mut prev_idle = 0.0f64;
            let mut has_live = false;
            let mut last_pct: i32 = -1;
            let mut last_charging = false;
            let mut prev_online_keys: Vec<String> = Vec::new();
            let mut active_key = String::new();
            let mut previous_devices = Vec::<String>::new();

            loop {
                if *stop_flag.lock().unwrap() {
                    break;
                }

                let forced = {
                    let mut f = force_poll_flag.lock().unwrap();
                    let was = *f;
                    *f = false;
                    was
                };

                let routing = routes.lock().unwrap().clone();
                let idle = get_idle_seconds();
                let just_woke = prev_idle > 20.0 && idle < 4.0;
                prev_idle = idle;

                let optimal_interval_secs = if last_charging {
                    30.0
                } else if (0..=20).contains(&last_pct) {
                    60.0
                } else {
                    180.0
                };

                let elapsed = last_success.elapsed().as_secs_f64();
                let active_user = idle < 45.0;

                // Zero-RF dongle-only check every 5s to detect switching between connected mice
                let mut newly_online_key: Option<String> = None;
                let mut device_switched = false;
                if active_user && !forced && last_online_check.elapsed().as_secs_f64() >= 5.0 {
                    last_online_check = Instant::now();
                    if routing.preferred.is_none() {
                        let devs = enumerate_devices();
                        let mut cur_online = Vec::new();
                        for d in &devs {
                            if check_dongle_online(d) == Some(true) {
                                cur_online.push(d.key.clone());
                            }
                        }
                        for k in &cur_online {
                            if !prev_online_keys.contains(k) && *k != active_key {
                                newly_online_key = Some(k.clone());
                                device_switched = true;
                                break;
                            }
                        }
                        if !device_switched
                            && !active_key.is_empty()
                            && !cur_online.contains(&active_key)
                            && !cur_online.is_empty()
                        {
                            newly_online_key = Some(cur_online[0].clone());
                            device_switched = true;
                        }
                        prev_online_keys = cur_online;
                    }
                }

                let should_poll = forced
                    || just_woke
                    || device_switched
                    || (!has_live && idle < 20.0)
                    || (active_user && elapsed >= optimal_interval_secs)
                    || (last_charging && elapsed >= 30.0);

                let now = now_epoch_secs();
                let settle_due = last_background.elapsed().as_secs() >= 30
                    && routing.settling.iter().any(|&(_, end)| now <= end);
                if should_poll || settle_due {
                    let devices = enumerate_devices();
                    let mut live = None;
                    let mut discovered = Vec::new();
                    let mut background = Vec::new();

                    if should_poll {
                        let mut order: Vec<usize> = Vec::with_capacity(devices.len());
                        if let Some(ref nk) = newly_online_key {
                            if let Some(pos) = devices.iter().position(|d| &d.key == nk) {
                                order.push(pos);
                            }
                        }
                        // A new wired connection may not implement the receiver online flag.
                        if !previous_devices.is_empty() {
                            for (i, d) in devices.iter().enumerate() {
                                if !previous_devices.contains(&d.key) && !order.contains(&i) {
                                    order.push(i);
                                }
                            }
                        }
                        if !active_key.is_empty() {
                            if let Some(pos) = devices.iter().position(|d| d.key == active_key) {
                                if !order.contains(&pos) {
                                    order.push(pos);
                                }
                            }
                        }
                        for i in 0..devices.len() {
                            if !order.contains(&i) {
                                order.push(i);
                            }
                        }

                        for idx in order {
                            let d = &devices[idx];
                            if routing
                                .preferred
                                .is_some_and(|pref| routing.owner(d, &devices) != Some(pref))
                            {
                                continue;
                            }
                            // Discover other online mice once, even when the first mouse
                            // already answered. Never sample an inactive receiver for this.
                            if live.is_some()
                                && (routing.owner(d, &devices).is_some()
                                    || check_dongle_online(d) != Some(true))
                            {
                                continue;
                            }
                            if let Some(r) = query_device(d, if forced { 1000 } else { 700 }) {
                                if live.is_none() {
                                    live = Some(r);
                                } else {
                                    discovered.push(r);
                                }
                            }
                        }
                    }

                    if settle_due {
                        last_background = Instant::now();
                        for &(idx, end) in &routing.settling {
                            if now > end {
                                continue;
                            }
                            let already_polled = live.iter().chain(&discovered).any(|r| {
                                devices.iter().any(|d| {
                                    d.key == r.device_key && routing.owner(d, &devices) == Some(idx)
                                })
                            });
                            if already_polled {
                                continue;
                            }
                            for dev in devices
                                .iter()
                                .filter(|d| routing.owner(d, &devices) == Some(idx))
                            {
                                if let Some(sample) = hid_mouse::query_online(dev) {
                                    background.push(sample);
                                    break;
                                }
                            }
                        }
                    }
                    if should_poll {
                        previous_devices = devices.iter().map(|d| d.key.clone()).collect();
                        if let Some(ref r) = live {
                            last_success = Instant::now();
                            has_live = true;
                            last_pct = r.percent;
                            last_charging = r.charging;
                            active_key = r.device_key.clone();
                            if !prev_online_keys.contains(&active_key) {
                                prev_online_keys.push(active_key.clone());
                            }
                        } else {
                            has_live = false;
                            last_charging = false;
                        }
                    }
                    if should_poll || !background.is_empty() {
                        *pending_poll.lock().unwrap() = Some(PollPacket {
                            foreground_poll: should_poll,
                            background,
                            devices,
                            live,
                            discovered,
                            routes: routing,
                        });
                        PostMessageW(hwnd_raw as HWND, WM_POLL_RESULT, 0, 0);
                    }
                }

                for _ in 0..10 {
                    if *stop_flag.lock().unwrap() || *force_poll_flag.lock().unwrap() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(180));
                }
            }
        });

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        app.remove_tray_icon();
        *app.stop_flag.lock().unwrap() = true;
        APP_PTR = ptr::null_mut();
    }
}

fn close_existing_instance() {
    unsafe {
        let h1 = FindWindowW(wide(HOST_CLASS).as_ptr(), ptr::null());
        if !h1.is_null() {
            PostMessageW(h1, WM_CLOSE, 0, 0);
            thread::sleep(Duration::from_millis(180));
        }
        let old_cls = wide("MouseBatteryRustBadge");
        let tray = FindWindowW(wide("Shell_TrayWnd").as_ptr(), ptr::null());
        if !tray.is_null() {
            let h2 = FindWindowExW(tray, ptr::null_mut(), old_cls.as_ptr(), ptr::null());
            if !h2.is_null() {
                PostMessageW(h2, WM_CLOSE, 0, 0);
                thread::sleep(Duration::from_millis(180));
            }
        }
    }
}

impl AppState {
    fn request_poll(&self) {
        if let Ok(mut f) = self.force_poll_flag.lock() {
            *f = true;
        }
    }

    fn spawn_update_check(&self, manual: bool, delay_secs: u64) {
        let hwnd_raw = self.host_hwnd as usize;
        let slot = Arc::clone(&self.pending_update);
        thread::spawn(move || {
            if delay_secs > 0 {
                thread::sleep(Duration::from_secs(delay_secs));
            }
            let info = check_latest_release();
            if let Ok(mut g) = slot.lock() {
                *g = Some(UpdateCheckPacket { manual, info });
            }
            unsafe {
                PostMessageW(hwnd_raw as HWND, WM_UPDATE_RESULT, 0, 0);
            }
        });
    }

    fn apply_update_check(&mut self, pkt: UpdateCheckPacket) {
        match pkt.info {
            Some(info) => {
                log_line(
                    "UPD",
                    &format!(
                        "Checked GitHub latest={} current=v{} newer={}",
                        info.latest_tag, CURRENT_VERSION, info.is_newer
                    ),
                );
                if info.is_newer {
                    self.flyout.update_tag = Some(info.latest_tag.clone());
                    let msg = format!(
                        "Version {} is available on GitHub (current: v{}). Click the update banner in the flyout to open the release page.",
                        info.latest_tag, CURRENT_VERSION
                    );
                    if pkt.manual {
                        self.show_battery_notification("Update Available", &msg, NIIF_INFO);
                    }
                    self.latest_update = Some(info);
                    self.sync_flyout();
                } else {
                    self.flyout.update_tag = None;
                    self.latest_update = None;
                    if pkt.manual {
                        let msg =
                            format!("You are running the latest version (v{}).", CURRENT_VERSION);
                        self.show_battery_notification("Up to Date", &msg, NIIF_INFO);
                    }
                }
            }
            None => {
                log_line("UPD", "Update check failed or no releases published yet");
                if pkt.manual {
                    self.show_battery_notification(
                        "Update Check",
                        "Could not reach GitHub Releases right now. Try again later.",
                        NIIF_WARNING,
                    );
                }
            }
        }
    }

    fn compute_estimate(&self) -> (String, String) {
        let Some(ref r) = self.reading else {
            return ("Waiting for reading...".to_string(), String::new());
        };
        if r.percent < 0 {
            return ("Waiting for reading...".to_string(), String::new());
        }

        if !r.awake {
            return (
                "Last reading".into(),
                format!(
                    "{} ago",
                    format_duration_mins(
                        (now_epoch_secs().saturating_sub(r.updated_epoch) / 60) as i32
                    )
                    .trim_start_matches('~')
                ),
            );
        }
        if r.charging {
            if r.raw_percent == 100 && r.percent == 100 {
                return (
                    "Fully charged (100%)".to_string(),
                    "Ready to unplug".to_string(),
                );
            }
            let charge = &self.profiles.current().charge;
            let primary = forecast_label(charge.forecast(now_epoch_secs()), true);
            let label = if !charge.anchored() {
                "Device reading"
            } else if r.raw_percent != r.percent {
                "Estimated charge"
            } else {
                "Charging via USB"
            };
            return (primary, label.into());
        }

        let profile = self.profiles.current();
        let samples = profile.rates.get(&r.polling_hz);
        if profile.charge.settling() {
            return ("Battery settling".into(), String::new());
        }
        let primary = forecast_label(
            samples.map_or(history::Forecast::Learning, |s| s.forecast(r.percent)),
            false,
        );
        let rate = samples.and_then(|samples| samples.rate());
        let now = now_epoch_secs();
        let secondary = if profile.last_full > 0 && now.saturating_sub(profile.last_full) > 60 {
            format!(
                "Since full: {}",
                format_duration_mins(((now - profile.last_full) / 60) as i32)
                    .trim_start_matches('~')
            )
        } else if let Some(rate) = rate {
            format!("~{rate:.1}%/hr")
        } else {
            String::new()
        };
        (primary, secondary)
    }

    fn build_tooltip(&self) -> String {
        if let Some(ref r) = self.reading {
            if r.percent >= 0 {
                let name = if r.product_name.is_empty() {
                    "Mouse"
                } else {
                    &r.product_name
                };
                let (est, _) = self.compute_estimate();
                let pct = format!("{}{}", if r.estimated { "~" } else { "" }, r.percent);
                return if r.voltage_mv > 0 {
                    format!(
                        "{}: {}% • {} ({:.2}V)",
                        name,
                        pct,
                        est,
                        r.voltage_mv as f64 / 1000.0
                    )
                } else {
                    format!("{}: {}% • {}", name, pct, est)
                };
            }
        }
        "Mouse Battery: Waiting for mouse wake".to_string()
    }

    fn add_or_update_tray_icon(&mut self) {
        let pct = self.reading.as_ref().map(|r| r.percent).unwrap_or(-1);
        let charging = self.reading.as_ref().map(|r| r.charging).unwrap_or(false);
        let awake = self.reading.as_ref().map(|r| r.awake).unwrap_or(false);
        let style = TrayIconStyle::from_i32(self.settings.tray_style);

        let new_hicon = create_battery_hicon(
            pct,
            charging,
            awake,
            self.settings.color_coded,
            self.is_light,
            self.settings.clear_taskbar_bg,
            style,
        );
        if new_hicon.is_null() {
            return;
        }

        let tip_str = self.build_tooltip();
        let mut sz_tip = [0u16; 128];
        for (i, ch) in tip_str.encode_utf16().take(127).enumerate() {
            sz_tip[i] = ch;
        }

        unsafe {
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = self.host_hwnd;
            nid.uID = TRAY_ICON_ID;
            nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
            nid.uCallbackMessage = WM_TRAY_CALLBACK;
            nid.hIcon = new_hicon;
            nid.szTip = sz_tip;

            if !self.tray_added {
                if Shell_NotifyIconW(NIM_ADD, &nid) != 0 {
                    self.tray_added = true;
                    nid.uTimeoutOrVersion = NOTIFYICON_VERSION_4;
                    Shell_NotifyIconW(NIM_SETVERSION, &nid);
                }
            } else {
                Shell_NotifyIconW(NIM_MODIFY, &nid);
            }

            if !self.current_hicon.is_null() {
                DestroyIcon(self.current_hicon);
            }
            self.current_hicon = new_hicon;
        }
    }

    fn remove_tray_icon(&mut self) {
        unsafe {
            if self.tray_added {
                let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
                nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
                nid.hWnd = self.host_hwnd;
                nid.uID = TRAY_ICON_ID;
                Shell_NotifyIconW(NIM_DELETE, &nid);
                self.tray_added = false;
            }
            if !self.current_hicon.is_null() {
                DestroyIcon(self.current_hicon);
                self.current_hicon = ptr::null_mut();
            }
        }
    }

    fn get_tray_icon_rect(&self) -> RECT {
        unsafe {
            let id = NOTIFYICONIDENTIFIER {
                cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
                hWnd: self.host_hwnd,
                uID: TRAY_ICON_ID,
                guidItem: GUID::default(),
            };
            let mut rc = RECT::default();
            if Shell_NotifyIconGetRect(&id, &mut rc) == 0 && rc.width() > 0 && rc.height() > 0 {
                return rc;
            }
            let mut pt = POINT::default();
            GetCursorPos(&mut pt);
            RECT {
                left: pt.x - 16,
                top: pt.y - 16,
                right: pt.x + 16,
                bottom: pt.y + 16,
            }
        }
    }

    fn get_dpi_scale(&self) -> f32 {
        unsafe {
            let tray = FindWindowW(wide("Shell_TrayWnd").as_ptr(), ptr::null());
            let target = if !tray.is_null() {
                tray
            } else {
                self.host_hwnd
            };
            let dpi = GetDpiForWindow(target);
            if (96..=480).contains(&dpi) {
                dpi as f32 / 96.0
            } else {
                1.0
            }
        }
    }

    fn show_battery_notification(&self, title: &str, body: &str, flags: u32) {
        if !self.tray_added {
            return;
        }
        let mut sz_title = [0u16; 64];
        for (i, ch) in title.encode_utf16().take(63).enumerate() {
            sz_title[i] = ch;
        }
        let mut sz_info = [0u16; 256];
        for (i, ch) in body.encode_utf16().take(255).enumerate() {
            sz_info[i] = ch;
        }
        unsafe {
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = self.host_hwnd;
            nid.uID = TRAY_ICON_ID;
            nid.uFlags = NIF_INFO;
            nid.szInfoTitle = sz_title;
            nid.szInfo = sz_info;
            nid.dwInfoFlags = flags;
            Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    fn check_battery_alerts(&mut self, live: &BatteryReading) {
        let name = if live.product_name.is_empty() {
            "Wireless Mouse"
        } else {
            &live.product_name
        };

        // 1. Fully charged (100%) notification while charging
        if live.charging {
            self.profiles.current_mut().warned_low = false;
            self.profiles.current_mut().warned_crit_10 = false;
            if live.raw_percent == 100
                && live.percent == 100
                && !self.profiles.current().notified_full_100
            {
                self.profiles.current_mut().notified_full_100 = true;
                if self.profiles.current().alerts {
                    let body = format!(
                        "{} reached 100%. Unplug to go wireless and preserve battery health.",
                        name
                    );
                    log_line(
                        "ALERT",
                        &format!("Fully charged (100%) notification sent for {}", name),
                    );
                    self.show_battery_notification("Mouse Fully Charged (100%)", &body, NIIF_INFO);
                }
            } else if live.raw_percent < 95 {
                self.profiles.current_mut().notified_full_100 = false;
            }
            return;
        }

        // Unplugged: reset full-charge flag once below 95%
        if live.percent < 95 {
            self.profiles.current_mut().notified_full_100 = false;
        }

        // 2. Low & Critical battery alerts with custom threshold + hysteresis
        let thr = self.profiles.current().threshold.clamp(15, 30);
        if live.percent > thr + 5 {
            self.profiles.current_mut().warned_low = false;
            self.profiles.current_mut().warned_crit_10 = false;
            return;
        }
        if live.percent > 15 {
            self.profiles.current_mut().warned_crit_10 = false;
        }

        if !self.profiles.current().alerts {
            return;
        }

        let (est, _) = self.compute_estimate();
        let remaining = if est.ends_with(" left") {
            format!(" ({est})")
        } else {
            String::new()
        };

        if live.percent <= 10 && !self.profiles.current().warned_crit_10 {
            self.profiles.current_mut().warned_crit_10 = true;
            self.profiles.current_mut().warned_low = true;
            let title = format!("Mouse Battery Critical ({}%)", live.percent);
            let body = format!(
                "{} is at {}%{}. Plug in now to charge!",
                name, live.percent, remaining
            );
            self.show_battery_notification(&title, &body, NIIF_ERROR);
        } else if live.percent <= thr && !self.profiles.current().warned_low {
            self.profiles.current_mut().warned_low = true;
            let title = format!("Mouse Battery Low ({}%)", live.percent);
            let body = format!(
                "{} has {}% remaining{}. Plug in soon.",
                name, live.percent, remaining
            );
            self.show_battery_notification(&title, &body, NIIF_WARNING);
        }
    }

    fn sync_flyout(&mut self) {
        let (est_p, est_s) = self.compute_estimate();
        let p = self.profiles.current();
        let spark = p.history.last_24h(now_epoch_secs());
        let mut view = self.settings.clone();
        view.low_alert_threshold = p.threshold;
        view.low_battery_alerts = p.alerts;
        let routes = self.profiles.routes();
        self.flyout.connected = self
            .devices
            .iter()
            .any(|d| routes.owner(d, &self.devices) == Some(self.profiles.active));
        self.flyout.names = self
            .profiles
            .mice
            .iter()
            .filter(|p| !p.connections.is_empty())
            .map(|p| p.name.clone())
            .collect();
        self.flyout.preferred = self.profiles.preferred;
        self.flyout.slow_receiver = self
            .live_device()
            .is_some_and(|d| d.product_name.to_ascii_lowercase().contains("1k"));
        self.flyout.cached_hz = p.hz;
        self.flyout.cached_dpi = p.dpi;
        self.flyout.current_name = p.name.clone();
        self.flyout
            .sync_data(&self.reading, &view, self.is_light, &est_p, &est_s, &spark);
    }

    fn apply_poll_packet(&mut self, pkt: PollPacket) {
        if pkt.routes != self.profiles.routes() {
            self.request_poll();
            return;
        }
        self.devices = pkt.devices;
        let mut refreshed = false;
        if !pkt.background.is_empty() {
            for mut sample in pkt.background {
                let Some(dev) = self.devices.iter().find(|d| d.key == sample.device_key) else {
                    continue;
                };
                let Some(idx) = pkt.routes.owner(dev, &self.devices) else {
                    continue;
                };
                let p = &mut self.profiles.mice[idx];
                if !p.charge.settling() {
                    continue;
                }
                p.observe(&mut sample);
                log_line(
                    "BG",
                    &format!(
                        "{} raw={}% disp={}% settling={}",
                        p.name,
                        sample.raw_percent,
                        sample.percent,
                        p.charge.settling()
                    ),
                );
                if idx == self.profiles.active && pkt.live.is_none() {
                    self.check_battery_alerts(&sample);
                    self.reading = Some(sample);
                    self.add_or_update_tray_icon();
                    refreshed = true;
                }
            }
            self.save_profiles();
        }
        if let Some(mut live) = pkt.live {
            let Some(dev) = self.devices.iter().find(|d| d.key == live.device_key) else {
                return;
            };
            let idx = self.profiles.resolve(dev, &self.devices, &self.settings);
            if idx != self.profiles.active {
                self.flyout.pressed = FlyoutAction::None;
                self.flyout.hovered = FlyoutAction::None;
            }
            self.profiles.select(idx);
            for mut sample in pkt.discovered {
                if let Some(other) = self.devices.iter().find(|d| d.key == sample.device_key) {
                    let i = self.profiles.resolve(other, &self.devices, &self.settings);
                    if i != idx {
                        self.profiles.mice[i].observe(&mut sample);
                    }
                }
            }
            self.profiles.current_mut().observe(&mut live);
            log_line(
                "POLL",
                &format!(
                    "{} ({}) raw={}% disp={}% {}mV chg={} {}Hz {}DPI",
                    live.product_name,
                    live.device_key,
                    live.raw_percent,
                    live.percent,
                    live.voltage_mv,
                    live.charging,
                    live.polling_hz,
                    live.dpi
                ),
            );

            self.reading = Some(live.clone());
            self.add_or_update_tray_icon();
            self.check_battery_alerts(&live);
            self.save_profiles();
        } else if pkt.foreground_poll && !refreshed {
            if let Some(ref mut r) = self.reading {
                self.profiles.current_mut().pause();
                r.awake = false;
                r.charging = false;
            }
            self.add_or_update_tray_icon();
        }

        self.sync_flyout();
    }

    fn save_profiles(&self) {
        *self.routes.lock().unwrap() = self.profiles.routes();
        self.profiles.save();
    }

    fn select_profile(&mut self, idx: Option<usize>) {
        if let Some(i) = idx {
            if i >= self.profiles.mice.len() {
                return;
            }
            self.profiles.select(i);
            self.reading = self.profiles.current().cached();
        }
        self.profiles.preferred = idx;
        self.save_profiles();
        self.add_or_update_tray_icon();
        self.request_poll();
    }

    fn live_device(&self) -> Option<DetectedDevice> {
        let r = self.reading.as_ref().filter(|r| r.awake)?;
        self.devices.iter().find(|d| d.key == r.device_key).cloned()
    }

    fn toggle_flyout(&mut self) {
        if self.flyout.visible && !self.flyout.closing {
            self.flyout.begin_close();
            return;
        }
        if self.flyout.recently_closed() {
            return;
        }
        self.request_poll();
        let anchor = self.get_tray_icon_rect();
        let dpi = self.get_dpi_scale();
        self.sync_flyout();
        self.flyout.open_above(anchor, dpi);
    }

    fn more_profiles(&mut self) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            for (i, p) in self.profiles.mice.iter().enumerate() {
                let flags = if self.profiles.preferred == Some(i) {
                    MF_CHECKED
                } else {
                    MF_STRING
                };
                AppendMenuW(
                    menu,
                    flags,
                    i + 1,
                    wide(&p.name.replace('&', "&&")).as_ptr(),
                );
            }
            let mut pt = POINT::default();
            GetCursorPos(&mut pt);
            let cmd = TrackPopupMenuEx(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY,
                pt.x,
                pt.y,
                self.flyout.hwnd,
                ptr::null(),
            );
            DestroyMenu(menu);
            if cmd > 0 {
                self.select_profile(Some(cmd as usize - 1));
            }
        }
    }

    fn show_context_menu(&mut self) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            const LINK_BASE: usize = 1000;
            const SPLIT: usize = 999;
            let source = self.live_device();
            if let Some(d) = source.as_ref() {
                let choices = CreatePopupMenu();
                let mut count = 0;
                for (i, p) in self.profiles.mice.iter().enumerate() {
                    if i != self.profiles.active {
                        AppendMenuW(
                            choices,
                            MF_STRING,
                            LINK_BASE + i,
                            wide(&format!("Link to {}", p.name.replace('&', "&&"))).as_ptr(),
                        );
                        count += 1;
                    }
                }
                if self.profiles.current().connections.len() > 1 {
                    AppendMenuW(
                        choices,
                        MF_STRING,
                        SPLIT,
                        wide("Use separate profile").as_ptr(),
                    );
                    count += 1;
                }
                if count > 0 {
                    const MF_POPUP: u32 = 0x10;
                    AppendMenuW(
                        menu,
                        MF_POPUP,
                        choices as usize,
                        wide(&format!(
                            "Connection · {}",
                            d.product_name.replace('&', "&&")
                        ))
                        .as_ptr(),
                    );
                } else {
                    DestroyMenu(choices);
                }
            }
            AppendMenuW(
                menu,
                MF_STRING,
                CMD_REFRESH,
                wide("Refresh Battery Now").as_ptr(),
            );
            AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
            AppendMenuW(
                menu,
                MF_STRING
                    | if self.settings.tray_style == 0 {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    },
                CMD_STYLE_NUM,
                wide("Icon Style: Number + Bar").as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING
                    | if self.settings.tray_style == 1 {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    },
                CMD_STYLE_BAT,
                wide("Icon Style: Battery Icon").as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING
                    | if self.settings.clear_taskbar_bg {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    },
                CMD_BACKDROP,
                wide("Dark Backdrop (Clear Taskbar)").as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING
                    | if self.settings.color_coded {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    },
                CMD_COLOR,
                wide("Color-Coded Battery Fill").as_ptr(),
            );
            let alert_txt = format!(
                "Battery Alerts (<= {}% & 100%)",
                self.profiles.current().threshold
            );
            AppendMenuW(
                menu,
                MF_STRING
                    | if self.profiles.current().alerts {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    },
                CMD_ALERTS,
                wide(&alert_txt).as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING,
                CMD_TEST_ALERT,
                wide("Test Low Battery Notification").as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING,
                CMD_OPEN_LOG,
                wide("Open Diagnostic Log").as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING,
                CMD_CHECK_UPDATE,
                wide(&format!("Check for Updates (v{})", CURRENT_VERSION)).as_ptr(),
            );
            AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
            AppendMenuW(
                menu,
                MF_STRING
                    | if is_startup_enabled() {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    },
                CMD_STARTUP,
                wide("Start with Windows").as_ptr(),
            );
            AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
            AppendMenuW(menu, MF_STRING, CMD_QUIT, wide("Exit").as_ptr());

            let mut pt = POINT::default();
            GetCursorPos(&mut pt);
            SetForegroundWindow(self.host_hwnd);
            let cmd = TrackPopupMenuEx(
                menu,
                TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
                pt.x,
                pt.y,
                self.host_hwnd,
                ptr::null(),
            ) as usize;
            DestroyMenu(menu);

            if cmd >= SPLIT {
                if let Some(d) = source.filter(|d| {
                    self.live_device()
                        .is_some_and(|current| current.key == d.key)
                }) {
                    self.profiles
                        .move_connection(&d, cmd.checked_sub(LINK_BASE), &self.settings);
                    self.reading = self.profiles.current().cached();
                    self.select_profile(self.profiles.preferred);
                    self.sync_flyout();
                }
                return;
            }
            match cmd {
                CMD_REFRESH => self.request_poll(),
                CMD_STYLE_NUM => handle_flyout_action(FlyoutAction::SetTrayStyle(0)),
                CMD_STYLE_BAT => handle_flyout_action(FlyoutAction::SetTrayStyle(1)),
                CMD_BACKDROP => handle_flyout_action(FlyoutAction::ToggleBackdrop),
                CMD_COLOR => handle_flyout_action(FlyoutAction::ToggleColor),
                CMD_ALERTS => handle_flyout_action(FlyoutAction::ToggleAlerts),
                CMD_TEST_ALERT => {
                    let thr = self.profiles.current().threshold;
                    let title = format!("Mouse Battery Low ({}%)", thr);
                    let body = format!(
                        "Wireless Mouse has {}% remaining. Plug in soon to charge.",
                        thr
                    );
                    log_line("ALERT", "Manual test low-battery notification triggered");
                    self.show_battery_notification(&title, &body, NIIF_WARNING);
                }
                CMD_OPEN_LOG => {
                    open_log_file();
                }
                CMD_CHECK_UPDATE => {
                    self.spawn_update_check(true, 0);
                }
                CMD_STARTUP => handle_flyout_action(FlyoutAction::ToggleStartup),
                CMD_QUIT => handle_flyout_action(FlyoutAction::Quit),
                _ => {}
            }
        }
    }
}

fn handle_flyout_action(act: FlyoutAction) {
    unsafe {
        if APP_PTR.is_null() {
            return;
        }
        let app = &mut *APP_PTR;
        match act {
            FlyoutAction::SetDpiStage(stage_idx) => {
                // Only write to the endpoint that supplied the current live reading.
                let target_dev = app.live_device();
                if target_dev.is_none()
                    || !app
                        .reading
                        .as_ref()
                        .is_some_and(|r| !r.dpi_stages.is_empty())
                {
                    return;
                }

                // Optimistically update UI immediately for snappy feel
                if let Some(ref mut r) = app.reading {
                    if stage_idx >= r.dpi_stages.len() {
                        return;
                    }
                    if let Some(&new_dpi) = r.dpi_stages.get(stage_idx) {
                        r.dpi_stage_idx = stage_idx;
                        r.dpi = new_dpi;
                        app.profiles.current_mut().dpi = new_dpi;
                    }
                }

                if let Some(dev) = target_dev {
                    let force_flag = Arc::clone(&app.force_poll_flag);
                    thread::spawn(move || {
                        let ok = set_dpi_stage(&dev, stage_idx as u8);
                        log_line("HID", &format!("set_dpi_stage({}) -> ok={}", stage_idx, ok));
                        if let Ok(mut f) = force_flag.lock() {
                            *f = true;
                        }
                    });
                }
            }
            FlyoutAction::AdjustDpi(delta) => {
                let target_dev = app.live_device();
                if target_dev.is_none()
                    || !app
                        .reading
                        .as_ref()
                        .is_some_and(|r| !r.dpi_stages.is_empty())
                {
                    return;
                }

                let mut stage_idx: u8 = 0;
                let mut next_dpi: u32 = 0;
                if let Some(ref mut r) = app.reading {
                    if r.dpi_stage_idx >= r.dpi_stages.len() {
                        return;
                    }
                    stage_idx = r.dpi_stage_idx as u8;
                    let cur = r.dpi_stages[r.dpi_stage_idx];
                    let raw_next = (cur as i32 + delta).clamp(50, 26000) as u32;
                    next_dpi = ((raw_next + 25) / 50) * 50;
                    r.dpi = next_dpi;
                    if let Some(slot) = r.dpi_stages.get_mut(stage_idx as usize) {
                        *slot = next_dpi;
                    }
                    app.profiles.current_mut().dpi = next_dpi;
                }

                if next_dpi >= 50 {
                    if let Some(dev) = target_dev {
                        let force_flag = Arc::clone(&app.force_poll_flag);
                        thread::spawn(move || {
                            let ok = set_stage_dpi_value(&dev, stage_idx, next_dpi);
                            log_line(
                                "HID",
                                &format!(
                                    "set_stage_dpi_value(stage={}, {} DPI) -> ok={}",
                                    stage_idx, next_dpi, ok
                                ),
                            );
                            if let Ok(mut f) = force_flag.lock() {
                                *f = true;
                            }
                        });
                    }
                }
            }
            FlyoutAction::SetPollingHz(hz) => {
                let target_dev = app.live_device();
                if target_dev.is_none() || !app.reading.as_ref().is_some_and(|r| r.polling_hz > 0) {
                    return;
                }

                if let Some(ref mut r) = app.reading {
                    r.polling_hz = hz;
                }
                app.profiles.current_mut().hz = hz;

                if let Some(dev) = target_dev {
                    let force_flag = Arc::clone(&app.force_poll_flag);
                    thread::spawn(move || {
                        let ok = set_polling_hz(&dev, hz);
                        log_line("HID", &format!("set_polling_hz({} Hz) -> ok={}", hz, ok));
                        if let Ok(mut f) = force_flag.lock() {
                            *f = true;
                        }
                    });
                }
            }
            FlyoutAction::SelectDevice(idx) => app.select_profile(idx.checked_sub(1)),
            FlyoutAction::More => app.more_profiles(),
            FlyoutAction::ShowSettings(settings) => app.flyout.settings_tab = settings,
            FlyoutAction::SetTrayStyle(style) => {
                app.settings.tray_style = style;
                app.settings.save();
                app.add_or_update_tray_icon();
            }
            FlyoutAction::SetThreshold(thr) => {
                app.profiles.current_mut().threshold = thr.clamp(15, 30);
                app.profiles.current_mut().warned_low = false;
                app.save_profiles();
            }
            FlyoutAction::ToggleBackdrop => {
                app.settings.clear_taskbar_bg = !app.settings.clear_taskbar_bg;
                app.settings.save();
                app.add_or_update_tray_icon();
            }
            FlyoutAction::ToggleColor => {
                app.settings.color_coded = !app.settings.color_coded;
                app.settings.save();
                app.add_or_update_tray_icon();
            }
            FlyoutAction::ToggleAlerts => {
                app.profiles.current_mut().alerts = !app.profiles.current().alerts;
                app.save_profiles();
            }
            FlyoutAction::ToggleStartup => {
                set_startup_enabled(!is_startup_enabled());
            }
            FlyoutAction::OpenUpdate => {
                let url = app
                    .latest_update
                    .as_ref()
                    .map(|u| u.release_url.clone())
                    .unwrap_or_else(releases_page_url);
                log_line("UPD", &format!("Opening release page: {}", url));
                open_url_in_browser(&url);
                app.flyout.begin_close();
                return;
            }
            FlyoutAction::Refresh => {
                app.request_poll();
            }
            FlyoutAction::Quit => {
                PostMessageW(app.host_hwnd, WM_CLOSE, 0, 0);
                return;
            }
            FlyoutAction::None => {}
        }
        app.sync_flyout();
    }
}

fn forecast_label(value: history::Forecast, charging: bool) -> String {
    use history::Forecast;
    let suffix = if charging { "to full" } else { "left" };
    match value {
        Forecast::Learning => "Learning".into(),
        Forecast::Finishing => "Finishing...".into(),
        Forecast::High(mins) => {
            let step = if charging || mins < 30.0 { 1.0 } else { 5.0 };
            format!(
                "{} {suffix}",
                format_duration_mins(((mins / step).round() * step) as i32)
            )
        }
        Forecast::Range(lo, hi) => {
            let (unit, div) = if lo >= 120.0 { ("h", 60.0) } else { ("m", 1.0) };
            let lower = ((lo / div).floor() as i32).max(1);
            let upper = ((hi / div).ceil() as i32).max(lower + 1);
            format!("{lower}–{upper}{unit} {suffix}")
        }
    }
}

fn format_duration_mins(total_mins: i32) -> String {
    let m = total_mins.max(1);
    let hrs = m / 60;
    let rem = m % 60;
    if hrs >= 24 {
        let days = hrs / 24;
        let rh = hrs % 24;
        if rh > 0 {
            format!("~{}d {}h", days, rh)
        } else {
            format!("~{}d", days)
        }
    } else if hrs > 0 {
        if rem > 0 {
            format!("~{}h {}m", hrs, rem)
        } else {
            format!("~{}h", hrs)
        }
    } else {
        format!("~{}m", m)
    }
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: UINT,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if APP_PTR.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let app = &mut *APP_PTR;

    if msg == app.taskbar_created_msg && msg != 0 {
        app.tray_added = false;
        app.add_or_update_tray_icon();
        return 0;
    }

    match msg {
        WM_TRAY_CALLBACK => {
            let ev = (lparam & 0xFFFF) as u32;
            match ev {
                NIN_SELECT | NIN_KEYSELECT => {
                    app.toggle_flyout();
                }
                WM_CONTEXTMENU => {
                    app.show_context_menu();
                }
                _ => {}
            }
            0
        }
        WM_DEVICECHANGE => {
            if wparam == DBT_DEVNODES_CHANGED {
                log_line("USB", "WM_DEVICECHANGE received — scheduling poll");
                SetTimer(hwnd, DEVCHANGE_TIMER_ID, 700, ptr::null());
            }
            0
        }
        WM_TIMER => {
            if wparam == THEME_TIMER_ID {
                let light = is_light_taskbar();
                if light != app.is_light {
                    app.is_light = light;
                    app.add_or_update_tray_icon();
                }
            } else if wparam == PROMOTE_TIMER_ID {
                promote_own_tray_icon();
                app.promote_attempts += 1;
                if app.promote_attempts >= 4 {
                    KillTimer(hwnd, PROMOTE_TIMER_ID);
                }
            } else if wparam == DEVCHANGE_TIMER_ID {
                KillTimer(hwnd, DEVCHANGE_TIMER_ID);
                app.request_poll();
            }
            0
        }
        WM_POLL_RESULT => {
            let pkt = app.pending_poll.lock().ok().and_then(|mut g| g.take());
            if let Some(p) = pkt {
                app.apply_poll_packet(p);
            }
            0
        }
        WM_UPDATE_RESULT => {
            let pkt = app.pending_update.lock().ok().and_then(|mut g| g.take());
            if let Some(p) = pkt {
                app.apply_update_check(p);
            }
            0
        }
        WM_CLOSE => {
            KillTimer(hwnd, THEME_TIMER_ID);
            KillTimer(hwnd, PROMOTE_TIMER_ID);
            KillTimer(hwnd, DEVCHANGE_TIMER_ID);
            app.remove_tray_icon();
            DestroyWindow(app.flyout.hwnd);
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn flyout_wnd_proc(
    hwnd: HWND,
    msg: UINT,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut FlyoutState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let fly = &mut *ptr;

    match msg {
        WM_ACTIVATE => {
            if (wparam & 0xFFFF) == WA_INACTIVE {
                fly.begin_close();
            }
            0
        }
        WM_KEYDOWN => {
            if wparam == VK_ESCAPE {
                fly.begin_close();
            }
            0
        }
        WM_TIMER => {
            fly.tick_animation();
            0
        }
        WM_MOUSEMOVE => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            fly.handle_mouse_move(x, y);
            0
        }
        WM_MOUSELEAVE => {
            fly.handle_mouse_leave();
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            fly.handle_lbutton_down(x, y);
            0
        }
        WM_LBUTTONUP => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            fly.handle_lbutton_up(x, y);
            0
        }
        WM_MOUSEWHEEL => {
            // Allow scrolling mouse wheel while hovering the DPI controls to adjust by ±50 DPI
            if matches!(
                fly.hovered,
                FlyoutAction::SetDpiStage(_) | FlyoutAction::AdjustDpi(_)
            ) {
                let wheel = ((wparam >> 16) & 0xFFFF) as i16;
                let step = if wheel > 0 { 50 } else { -50 };
                handle_flyout_action(FlyoutAction::AdjustDpi(step));
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[test]
fn compact_forecast_labels() {
    use history::Forecast;
    assert_eq!(
        forecast_label(Forecast::Range(18., 24.), true),
        "18–24m to full"
    );
    assert_eq!(
        forecast_label(Forecast::Range(300., 420.), false),
        "5–7h left"
    );
    assert_eq!(forecast_label(Forecast::High(370.), false), "~6h 10m left");
}
