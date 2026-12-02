//! Native Rust Windows 11 System Tray Mouse Battery Indicator
//!
//! Architecture highlights:
//! - Real Windows 11 system tray icon (`Shell_NotifyIconW`) placed natively to the RIGHT
//!   of the "^" arrow (auto-promoted out of overflow, zero overlap, 100% native taskbar
//!   auto-hide animation fluidity).
//! - 100% anti-cheat safe (zero hooks, zero process scanning, zero `SendInput`, zero
//!   game-covering overlays; HID polling touches only vendor UsagePage 0xFF02 briefly).
//! - Live battery %, voltage, polling rate & DPI, smart calibrated charging %, 24h
//!   sparkline history, "since last full charge" timer, custom low-battery threshold
//!   notifications, and 100% "Fully Charged" alert.

#![windows_subsystem = "windows"]

mod flyout;
mod gfx;
mod hid_mouse;
mod history;
mod logger;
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
use history::BatteryHistory;
use logger::{log_line, open_log_file};
use settings::{
    is_light_taskbar, is_startup_enabled, promote_own_tray_icon, set_startup_enabled, AppSettings,
};
use tray_icon::{create_battery_hicon, TrayIconStyle};
use updater::{check_latest_release, open_url_in_browser, releases_page_url, UpdateInfo, CURRENT_VERSION};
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
    devices: Vec<DetectedDevice>,
    live: Option<BatteryReading>,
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
    history: BatteryHistory,
    is_light: bool,
    flyout: Box<FlyoutState>,
    pending_poll: Arc<Mutex<Option<PollPacket>>>,
    pending_update: Arc<Mutex<Option<UpdateCheckPacket>>>,
    latest_update: Option<UpdateInfo>,
    force_poll_flag: Arc<Mutex<bool>>,
    stop_flag: Arc<Mutex<bool>>,
    promote_attempts: u8,
    // Drain-rate learning baseline (active discharging session)
    drain_base_pct: i32,
    drain_base_epoch: u64,
    active_drain_secs: f64,
    last_sample_epoch: u64,
    // Notification hysteresis flags (prevent duplicate alerts)
    warned_low: bool,
    warned_crit_10: bool,
    notified_full_100: bool,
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
    let history = BatteryHistory::load(now_epoch_secs());
    log_line(
        "BOOT",
        &format!(
            "MouseBatteryTaskbar v{} started (cached={}% mv={} chg={} hz={} dpi={} dev='{}')",
            CURRENT_VERSION,
            settings.last_percent,
            settings.last_voltage_mv,
            settings.last_charging,
            settings.last_polling_hz,
            settings.last_dpi,
            settings.last_device_key
        ),
    );

    let cached_reading = if (0..=100).contains(&settings.last_percent) {
        Some(BatteryReading {
            device_key: settings.last_device_key.clone(),
            product_name: settings.last_product_name.clone(),
            percent: settings.last_percent,
            raw_percent: settings.last_percent,
            charging: settings.last_charging,
            voltage_mv: settings.last_voltage_mv,
            polling_hz: settings.last_polling_hz,
            dpi: settings.last_dpi,
            dpi_stages: Vec::new(),
            dpi_stage_idx: 0,
            awake: false,
            updated_epoch: settings.last_updated_epoch,
        })
    } else {
        None
    };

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
            history,
            is_light: is_light_taskbar(),
            flyout,
            pending_poll: Arc::clone(&pending_poll),
            pending_update: Arc::clone(&pending_update),
            latest_update: None,
            force_poll_flag: Arc::clone(&force_poll_flag),
            stop_flag: Arc::clone(&stop_flag),
            promote_attempts: 0,
            drain_base_pct: -1,
            drain_base_epoch: 0,
            active_drain_secs: 0.0,
            last_sample_epoch: 0,
            warned_low: false,
            warned_crit_10: false,
            notified_full_100: false,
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
            let mut prev_idle = 0.0f64;
            let mut has_live = false;
            let mut last_pct: i32 = -1;
            let mut last_charging = false;
            let mut prev_online_keys: Vec<String> = Vec::new();
            let mut active_key = String::new();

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

                let idle = get_idle_seconds();
                let just_woke = prev_idle > 20.0 && idle < 4.0;
                prev_idle = idle;

                let optimal_interval_secs = if last_charging {
                    30.0
                } else if last_pct >= 0 && last_pct <= 20 {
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
                    let pref = AppSettings::load().preferred_device;
                    if pref.is_empty() {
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

                if should_poll {
                    let pref = AppSettings::load().preferred_device;
                    let devices = enumerate_devices();
                    let mut live = None;

                    if !pref.is_empty() {
                        if let Some(d) = devices
                            .iter()
                            .find(|d| d.key.eq_ignore_ascii_case(&pref))
                        {
                            live = query_device(d, if forced { 1100 } else { 800 });
                        }
                    } else {
                        let mut order: Vec<usize> = Vec::with_capacity(devices.len());
                        if let Some(ref nk) = newly_online_key {
                            if let Some(pos) = devices.iter().position(|d| &d.key == nk) {
                                order.push(pos);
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
                            if let Some(r) =
                                query_device(&devices[idx], if forced { 1000 } else { 700 })
                            {
                                live = Some(r);
                                break;
                            }
                        }
                    }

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

                    *pending_poll.lock().unwrap() = Some(PollPacket { devices, live });
                    PostMessageW(hwnd_raw as HWND, WM_POLL_RESULT, 0, 0);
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
                        let msg = format!("You are running the latest version (v{}).", CURRENT_VERSION);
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

    /// Piecewise-linear 1S LiPo open-circuit voltage (mV) -> % discharge curve.
    fn voltage_mv_to_pct(mv: i32) -> i32 {
        const TABLE: [(i32, i32); 11] = [
            (3500, 0),
            (3680, 10),
            (3740, 20),
            (3790, 30),
            (3850, 45),
            (3915, 55),
            (3950, 60),
            (3990, 70),
            (4050, 85),
            (4120, 95),
            (4200, 100),
        ];
        if mv <= TABLE[0].0 {
            return 0;
        }
        if mv >= TABLE[TABLE.len() - 1].0 {
            return 100;
        }
        for w in TABLE.windows(2) {
            let (v0, p0) = w[0];
            let (v1, p1) = w[1];
            if mv >= v0 && mv <= v1 {
                let frac = (mv - v0) as f32 / (v1 - v0) as f32;
                return (p0 as f32 + frac * (p1 - p0) as f32).round() as i32;
            }
        }
        50
    }

    /// Returns true if two `VID:PID` device keys share the same USB vendor ID
    /// (e.g., wireless dongle `373B:101B` and wired USB mode `373B:1016` of the same mouse).
    fn same_vendor(a: &str, b: &str) -> bool {
        let va = a.split(':').next().unwrap_or("");
        let vb = b.split(':').next().unwrap_or("");
        !va.is_empty() && va.eq_ignore_ascii_case(vb)
    }

    /// Computes live voltage-calibrated display % while charging by measuring the exact
    /// USB constant-current (CC) voltage spike (`charge_mv_spike`) during the first ~65s
    /// of plug-in and tapering it only during the constant-voltage (CV) phase (> 4150 mV).
    fn calibrate_charging_percent(&mut self, live: &BatteryReading, now: u64) -> i32 {
        if live.raw_percent >= 100 {
            return 100;
        }

        let elapsed = now.saturating_sub(self.settings.charge_start_epoch);

        // Measure and refine the settled CC voltage spike over the first ~65s of charging,
        // since the USB charger IC takes ~30-50s to ramp up to full CC current.
        if elapsed <= 65 && self.settings.pre_charge_mv > 3300 && live.voltage_mv > 3500 {
            let expected_ocv_gain = ((elapsed as i32) * 8) / 60;
            let raw_jump = live.voltage_mv - self.settings.pre_charge_mv - expected_ocv_gain;
            if raw_jump >= 60 {
                let measured = raw_jump.clamp(60, 240);
                if measured > self.settings.charge_mv_spike {
                    self.settings.charge_mv_spike = measured;
                    log_line(
                        "CAL",
                        &format!(
                            "Measured USB charge voltage spike: +{} mV (pre={} mV -> chg={} mV, t={}s)",
                            measured, self.settings.pre_charge_mv, live.voltage_mv, elapsed
                        ),
                    );
                }
            }
        }

        let spike = if self.settings.charge_mv_spike > 0 {
            self.settings.charge_mv_spike
        } else if elapsed <= 65 && self.settings.pre_charge_mv > 3300 && live.voltage_mv > 3500 {
            // Charger hasn't finished initial ramp yet; use instantaneous delta so display stays steady
            (live.voltage_mv - self.settings.pre_charge_mv).clamp(0, 240)
        } else {
            150 // Typical CC charge IR + polarization jump if app started already plugged in
        };

        let mut est = if live.voltage_mv >= 3500 {
            // CC phase (<= 4150 mV): constant current -> full spike subtraction.
            // CV phase (> 4150 mV): current tapers smoothly toward 0 as cell reaches 4200 mV.
            let taper = if live.voltage_mv <= 4150 {
                1.0f32
            } else {
                (((4200 - live.voltage_mv).max(0) as f32) / 50.0)
                    .clamp(0.0, 1.0)
                    .sqrt()
            };
            let est_ocv = (live.voltage_mv as f32 - spike as f32 * taper).round() as i32;
            Self::voltage_mv_to_pct(est_ocv)
        } else {
            let taper = ((100 - live.raw_percent).max(0) as f32 / 50.0).min(1.0);
            live.raw_percent - (18.0 * taper).round() as i32
        };

        // Keep monotonic upward climb during an active charging session
        if self.settings.last_charging && self.settings.last_percent >= 0 {
            est = est.max(self.settings.last_percent);
        } else if self.settings.pre_charge_pct >= 0 && elapsed < 10800 {
            est = est.max(self.settings.pre_charge_pct);
        }

        // Allow smooth 95->99% climb during late CV trickle when firmware holds raw at 95%
        let cap = if live.raw_percent >= 95 {
            99
        } else if self.settings.pre_charge_pct >= 0 {
            live.raw_percent.max(self.settings.pre_charge_pct)
        } else {
            live.raw_percent
        };

        est.min(cap).clamp(1, 99)
    }

    fn compute_estimate(&self) -> (String, String) {
        let Some(ref r) = self.reading else {
            return ("Waiting for reading...".to_string(), String::new());
        };
        if r.percent < 0 {
            return ("Waiting for reading...".to_string(), String::new());
        }

        if r.charging {
            if r.raw_percent >= 100 {
                return ("Fully charged (100%)".to_string(), "Ready to unplug".to_string());
            }
            let rem_pct = (100 - r.percent).max(2) as f32;
            let mins_left = (rem_pct * 0.78).round().max(4.0) as i32;
            let primary = format!("Est. {} to full", format_duration_mins(mins_left));
            let secondary = if r.raw_percent > r.percent + 2 {
                format!("Raw {}% (USB voltage+)", r.raw_percent)
            } else {
                "Charging via USB".to_string()
            };
            return (primary, secondary);
        }

        // Discharging estimate using live polling rate prior or learned real-world drain rate
        let hz = if r.polling_hz > 0 {
            r.polling_hz
        } else {
            self.settings.last_polling_hz
        };
        let prior_rate = match hz {
            7000..=10000 => 3.8f32,
            3000..=6999 => 2.5f32,
            1500..=2999 => 1.7f32,
            750..=1499 => 0.9f32,
            1..=749 => 0.6f32,
            _ => {
                if r.product_name.to_ascii_lowercase().contains("8k") {
                    3.5f32
                } else {
                    0.9f32
                }
            }
        };

        let rate = if self.settings.learned_drain_pct_per_hr > 0.25 {
            self.settings.learned_drain_pct_per_hr
        } else {
            prior_rate
        };

        let hours = (r.percent as f32 / rate).max(0.0);
        let mins = (hours * 60.0).round() as i32;
        let primary = format!("Est. {} left", format_duration_mins(mins));

        let now = now_epoch_secs();
        let secondary = if self.settings.last_full_charge_epoch > 0
            && now > self.settings.last_full_charge_epoch + 60
        {
            let since_mins = ((now - self.settings.last_full_charge_epoch) / 60) as i32;
            format!("Since full: {}", format_duration_mins(since_mins).trim_start_matches('~'))
        } else if self.settings.learned_drain_pct_per_hr > 0.25 {
            format!("~{:.1}%/hr (learned)", rate)
        } else if hz > 0 {
            format!("~{:.1}%/hr ({}Hz est.)", rate, hz)
        } else {
            format!("~{:.1}%/hr", rate)
        };
        (primary, secondary)
    }

    fn update_drain_and_charge_tracking(&mut self, live: &mut BatteryReading) {
        let now = live.updated_epoch;
        let same_device = !self.settings.last_device_key.is_empty()
            && self
                .settings
                .last_device_key
                .eq_ignore_ascii_case(&live.device_key);
        let stale_gap = self.settings.last_updated_epoch == 0
            || now.saturating_sub(self.settings.last_updated_epoch) > 7200;

        let recent_transition = self.settings.last_updated_epoch > 0
            && now.saturating_sub(self.settings.last_updated_epoch) <= 180;
        let same_vendor_recent = !same_device
            && recent_transition
            && Self::same_vendor(&self.settings.last_device_key, &live.device_key);

        if live.charging {
            if !self.settings.last_charging {
                let wired_handoff = same_vendor_recent
                    && self.settings.last_voltage_mv > 3300
                    && (live.voltage_mv == 0
                        || (live.voltage_mv >= self.settings.last_voltage_mv - 40
                            && live.voltage_mv <= self.settings.last_voltage_mv + 280));
                if (same_device || wired_handoff) && self.settings.last_percent >= 0 {
                    // Carry pre-charge baseline across wireless dongle -> wired USB switch
                    self.settings.pre_charge_pct = self.settings.last_percent;
                    self.settings.pre_charge_mv = self.settings.last_voltage_mv;
                } else {
                    self.settings.pre_charge_pct = -1;
                    self.settings.pre_charge_mv = 0;
                }
                self.settings.charge_mv_spike = 0;
                self.settings.charge_start_epoch = now;
                log_line(
                    "CHG",
                    &format!(
                        "Charging started on {} (prev={}, pre={}% {}mV, raw={}% {}mV)",
                        live.device_key,
                        self.settings.last_device_key,
                        self.settings.pre_charge_pct,
                        self.settings.pre_charge_mv,
                        live.raw_percent,
                        live.voltage_mv
                    ),
                );
            }

            live.percent = self.calibrate_charging_percent(live, now);

            if live.raw_percent >= 100 {
                self.settings.last_full_charge_epoch = now;
            }

            self.drain_base_pct = -1;
            self.active_drain_secs = 0.0;
            self.last_sample_epoch = now;
            return;
        }

        // Just unplugged from charging -> cap temporary LiPo surface-charge spike
        if self.settings.last_charging {
            self.settings.last_unplug_epoch = now;
            let prev_chg_pct = self.settings.last_percent;
            if live.raw_percent >= 100 && live.voltage_mv >= 4160 {
                self.settings.last_full_charge_epoch = now;
            }
            if (same_device || same_vendor_recent)
                && prev_chg_pct >= 0
                && live.raw_percent > prev_chg_pct + 4
                && live.raw_percent < 100
            {
                let capped = (prev_chg_pct + 3).min(live.raw_percent);
                log_line(
                    "SMOOTH",
                    &format!(
                        "Post-unplug surface charge capped: raw={}% -> {}% (was {}% charging, {}mV)",
                        live.raw_percent, capped, prev_chg_pct, live.voltage_mv
                    ),
                );
                live.percent = capped;
            }
            self.drain_base_pct = live.percent;
            self.drain_base_epoch = now;
            self.active_drain_secs = 0.0;
            self.last_sample_epoch = now;
            return;
        }

        // Unplugged anti-bounce filter (battery cannot gain charge while wireless!)
        if same_device && !stale_gap && self.settings.last_percent >= 0 {
            let prev = self.settings.last_percent;
            if live.percent > prev {
                // Prevent upward rebound from load-sag recovery or post-unplug surface charge
                log_line(
                    "SMOOTH",
                    &format!(
                        "Anti-bounce clamped upward rebound: raw={}% -> kept {}% ({}mV)",
                        live.raw_percent, prev, live.voltage_mv
                    ),
                );
                live.percent = prev;
            }
        }

        if live.raw_percent >= 100 && live.voltage_mv >= 4160 && self.settings.last_full_charge_epoch == 0 {
            self.settings.last_full_charge_epoch = now;
        }

        if self.drain_base_pct < 0 || live.percent > self.drain_base_pct {
            self.drain_base_pct = live.percent;
            self.drain_base_epoch = now;
            self.active_drain_secs = 0.0;
            self.last_sample_epoch = now;
            return;
        }

        if self.last_sample_epoch > 0 && now > self.last_sample_epoch {
            let dt = (now - self.last_sample_epoch) as f64;
            if dt <= 360.0 {
                self.active_drain_secs += dt;
            }
        }
        self.last_sample_epoch = now;

        let dropped = self.drain_base_pct - live.percent;
        if dropped >= 2 && self.active_drain_secs >= 900.0 {
            let obs_rate = ((dropped as f64) / (self.active_drain_secs / 3600.0)) as f32;
            if (0.3..=12.0).contains(&obs_rate) {
                if self.settings.learned_drain_pct_per_hr <= 0.25 {
                    self.settings.learned_drain_pct_per_hr = obs_rate;
                } else {
                    self.settings.learned_drain_pct_per_hr =
                        self.settings.learned_drain_pct_per_hr * 0.7 + obs_rate * 0.3;
                }
                log_line(
                    "DRAIN",
                    &format!(
                        "Updated learned drain rate: {:.2}%/hr (dropped {}% over {:.0}s)",
                        self.settings.learned_drain_pct_per_hr, dropped, self.active_drain_secs
                    ),
                );
                self.drain_base_pct = live.percent;
                self.drain_base_epoch = now;
                self.active_drain_secs = 0.0;
            }
        }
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
                let est_short = est.strip_prefix("Est. ").unwrap_or(&est);
                return if r.voltage_mv > 0 {
                    format!(
                        "{}: {}% • {} ({:.2}V)",
                        name,
                        r.percent,
                        est_short,
                        r.voltage_mv as f64 / 1000.0
                    )
                } else {
                    format!("{}: {}% • {}", name, r.percent, est_short)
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
            let target = if !tray.is_null() { tray } else { self.host_hwnd };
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
            self.warned_low = false;
            self.warned_crit_10 = false;
            if live.raw_percent >= 100 && !self.notified_full_100 {
                self.notified_full_100 = true;
                if self.settings.low_battery_alerts {
                    let body = format!(
                        "{} reached 100%. Unplug to go wireless and preserve battery health.",
                        name
                    );
                    log_line("ALERT", &format!("Fully charged (100%) notification sent for {}", name));
                    self.show_battery_notification("Mouse Fully Charged (100%)", &body, NIIF_INFO);
                }
            } else if live.raw_percent < 95 {
                self.notified_full_100 = false;
            }
            return;
        }

        // Unplugged: reset full-charge flag once below 95%
        if live.percent < 95 {
            self.notified_full_100 = false;
        }

        // 2. Low & Critical battery alerts with custom threshold + hysteresis
        let thr = self.settings.low_alert_threshold.clamp(15, 30);
        if live.percent > thr + 5 {
            self.warned_low = false;
            self.warned_crit_10 = false;
            return;
        }
        if live.percent > 15 {
            self.warned_crit_10 = false;
        }

        if !self.settings.low_battery_alerts {
            return;
        }

        let (est, _) = self.compute_estimate();
        let est_short = est.strip_prefix("Est. ").unwrap_or(&est);

        if live.percent <= 10 && !self.warned_crit_10 {
            self.warned_crit_10 = true;
            self.warned_low = true;
            let title = format!("Mouse Battery Critical ({}%)", live.percent);
            let body = format!(
                "{} is at {}% ({}). Plug in now to charge!",
                name, live.percent, est_short
            );
            self.show_battery_notification(&title, &body, NIIF_ERROR);
        } else if live.percent <= thr && !self.warned_low {
            self.warned_low = true;
            let title = format!("Mouse Battery Low ({}%)", live.percent);
            let body = format!(
                "{} has {}% remaining ({}). Plug in soon.",
                name, live.percent, est_short
            );
            self.show_battery_notification(&title, &body, NIIF_WARNING);
        }
    }

    fn sync_flyout(&mut self) {
        let (est_p, est_s) = self.compute_estimate();
        let spark = self.history.last_24h(now_epoch_secs());
        self.flyout.sync_data(
            &self.reading,
            &self.devices,
            &self.settings,
            self.is_light,
            &est_p,
            &est_s,
            &spark,
        );
    }

    fn apply_poll_packet(&mut self, pkt: PollPacket) {
        self.devices = pkt.devices;
        if let Some(mut live) = pkt.live {
            self.update_drain_and_charge_tracking(&mut live);
            self.settings.last_percent = live.percent;
            self.settings.last_charging = live.charging;
            self.settings.last_voltage_mv = live.voltage_mv;
            if live.polling_hz > 0 {
                self.settings.last_polling_hz = live.polling_hz;
            }
            if live.dpi > 0 {
                self.settings.last_dpi = live.dpi;
            }
            self.settings.last_device_key = live.device_key.clone();
            self.settings.last_product_name = live.product_name.clone();
            self.settings.last_updated_epoch = live.updated_epoch;
            self.settings.save();

            self.history
                .record(live.updated_epoch, live.percent, live.charging);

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
        } else {
            if let Some(ref mut r) = self.reading {
                r.awake = false;
                r.charging = false;
            }
            self.add_or_update_tray_icon();
        }

        self.sync_flyout();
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

    fn show_context_menu(&mut self) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            AppendMenuW(menu, MF_STRING, CMD_REFRESH, wide("Refresh Battery Now").as_ptr());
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
                self.settings.low_alert_threshold
            );
            AppendMenuW(
                menu,
                MF_STRING
                    | if self.settings.low_battery_alerts {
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

            match cmd {
                CMD_REFRESH => self.request_poll(),
                CMD_STYLE_NUM => handle_flyout_action(FlyoutAction::SetTrayStyle(0)),
                CMD_STYLE_BAT => handle_flyout_action(FlyoutAction::SetTrayStyle(1)),
                CMD_BACKDROP => handle_flyout_action(FlyoutAction::ToggleBackdrop),
                CMD_COLOR => handle_flyout_action(FlyoutAction::ToggleColor),
                CMD_ALERTS => handle_flyout_action(FlyoutAction::ToggleAlerts),
                CMD_TEST_ALERT => {
                    let thr = self.settings.low_alert_threshold;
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
                // Find the active device (or preferred device) and send hardware DPI switch
                let target_key = app
                    .reading
                    .as_ref()
                    .map(|r| r.device_key.clone())
                    .filter(|k| !k.is_empty())
                    .unwrap_or_else(|| app.settings.preferred_device.clone());
                let target_dev = app
                    .devices
                    .iter()
                    .find(|d| d.key.eq_ignore_ascii_case(&target_key))
                    .or_else(|| app.devices.first())
                    .cloned();

                // Optimistically update UI immediately for snappy feel
                if let Some(ref mut r) = app.reading {
                    if let Some(&new_dpi) = r.dpi_stages.get(stage_idx) {
                        r.dpi_stage_idx = stage_idx;
                        r.dpi = new_dpi;
                        app.settings.last_dpi = new_dpi;
                        app.settings.save();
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
                let target_key = app
                    .reading
                    .as_ref()
                    .map(|r| r.device_key.clone())
                    .filter(|k| !k.is_empty())
                    .unwrap_or_else(|| app.settings.preferred_device.clone());
                let target_dev = app
                    .devices
                    .iter()
                    .find(|d| d.key.eq_ignore_ascii_case(&target_key))
                    .or_else(|| app.devices.first())
                    .cloned();

                let mut stage_idx: u8 = 0;
                let mut next_dpi: u32 = 0;
                if let Some(ref mut r) = app.reading {
                    stage_idx = r.dpi_stage_idx as u8;
                    let cur = if r.dpi > 0 { r.dpi } else { app.settings.last_dpi.max(800) };
                    let raw_next = (cur as i32 + delta).clamp(50, 26000) as u32;
                    next_dpi = ((raw_next + 25) / 50) * 50;
                    r.dpi = next_dpi;
                    if let Some(slot) = r.dpi_stages.get_mut(stage_idx as usize) {
                        *slot = next_dpi;
                    }
                    app.settings.last_dpi = next_dpi;
                    app.settings.save();
                }

                if next_dpi >= 50 {
                    if let Some(dev) = target_dev {
                        let force_flag = Arc::clone(&app.force_poll_flag);
                        thread::spawn(move || {
                            let ok = set_stage_dpi_value(&dev, stage_idx, next_dpi);
                            log_line(
                                "HID",
                                &format!("set_stage_dpi_value(stage={}, {} DPI) -> ok={}", stage_idx, next_dpi, ok),
                            );
                            if let Ok(mut f) = force_flag.lock() {
                                *f = true;
                            }
                        });
                    }
                }
            }
            FlyoutAction::SetPollingHz(hz) => {
                let target_key = app
                    .reading
                    .as_ref()
                    .map(|r| r.device_key.clone())
                    .filter(|k| !k.is_empty())
                    .unwrap_or_else(|| app.settings.preferred_device.clone());
                let target_dev = app
                    .devices
                    .iter()
                    .find(|d| d.key.eq_ignore_ascii_case(&target_key))
                    .or_else(|| app.devices.first())
                    .cloned();

                if let Some(ref mut r) = app.reading {
                    r.polling_hz = hz;
                }
                app.settings.last_polling_hz = hz;
                app.settings.save();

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
            FlyoutAction::SelectDevice(idx) => {
                if idx == 0 {
                    app.settings.preferred_device.clear();
                } else if let Some(d) = app.devices.get(idx - 1) {
                    app.settings.preferred_device = d.key.clone();
                }
                app.settings.save();
                app.request_poll();
            }
            FlyoutAction::SetTrayStyle(style) => {
                app.settings.tray_style = style;
                app.settings.save();
                app.add_or_update_tray_icon();
            }
            FlyoutAction::SetThreshold(thr) => {
                app.settings.low_alert_threshold = thr.clamp(15, 30);
                app.warned_low = false;
                app.settings.save();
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
                app.settings.low_battery_alerts = !app.settings.low_battery_alerts;
                app.settings.save();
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
