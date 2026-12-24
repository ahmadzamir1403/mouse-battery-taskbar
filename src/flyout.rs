//! Native battery card with mouse profiles, a rolling chart, and two control tabs.

use std::ptr;

use crate::gfx::*;
use crate::hid_mouse::BatteryReading;
use crate::history::HistoryPoint;
use crate::settings::{is_startup_enabled, AppSettings};
use crate::win32::*;

const FLYOUT_CLASS: &str = "MouseBatteryRustFlyout";
const ANIM_TIMER_ID: usize = 201;

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum FlyoutAction {
    None,
    SetDpiStage(usize),  // 0..N onboard mouse DPI stage
    AdjustDpi(i32),      // Adjust active stage DPI by delta (e.g. -100, -50, +50, +100)
    SetPollingHz(u32),   // Switch hardware polling rate (125..8000 Hz)
    SelectDevice(usize), // 0 = Auto, 1.. = profile index + 1
    More,
    ShowSettings(bool),
    SetTrayStyle(i32), // 0 = % + Bar, 1 = Battery icon
    SetThreshold(i32), // 15, 20, 25, 30
    ToggleBackdrop,
    ToggleColor,
    ToggleAlerts,
    ToggleStartup,
    OpenUpdate,
    Refresh,
    Quit,
}

#[derive(Copy, Clone)]
struct HitZone {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    action: FlyoutAction,
}

impl HitZone {
    fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

pub struct FlyoutState {
    pub hwnd: HWND,
    pub visible: bool,
    pub closing: bool,
    pub last_deactivated_tick: u32,
    pub open_anim: f32,
    pub toggle_backdrop_t: f32,
    pub toggle_color_t: f32,
    pub toggle_alerts_t: f32,
    pub toggle_startup_t: f32,
    pub target_x: i32,
    pub target_y: i32,
    pub dpi_scale: f32,
    pub is_light: bool,
    pub hovered: FlyoutAction,
    pub pressed: FlyoutAction,
    pub tracking_mouse: bool,
    zones: Vec<HitZone>,
    pub on_action: Option<fn(FlyoutAction)>,
    pub reading: Option<BatteryReading>,
    pub settings_tab: bool,
    pub names: Vec<String>,
    pub current_name: String,
    pub preferred: Option<usize>,
    pub connected: bool,
    pub cached_hz: u32,
    pub cached_dpi: u32,
    pub slow_receiver: bool,
    pub settings: AppSettings,
    pub est_primary: String,
    pub est_secondary: String,
    pub sparkline: Vec<HistoryPoint>,
    pub update_tag: Option<String>,
}

impl FlyoutState {
    pub fn logical_width() -> f32 {
        364.0
    }
    pub fn logical_height(&self) -> f32 {
        // Exact symmetric 16px outer padding (+44px only when an update banner is shown)
        let extra = if self.update_tag.is_some() { 44.0 } else { 0.0 };
        570.0 + extra
    }
    fn shadow_pad() -> f32 {
        14.0
    }

    pub fn create(
        hinst: HINSTANCE,
        wnd_proc: WNDPROC,
        settings: &AppSettings,
        on_action: fn(FlyoutAction),
    ) -> Box<Self> {
        unsafe {
            let cls = wide(FLYOUT_CLASS);
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: ptr::null_mut(),
                hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW as *const u16),
                hbrBackground: ptr::null_mut(),
                lpszMenuName: ptr::null(),
                lpszClassName: cls.as_ptr(),
                hIconSm: ptr::null_mut(),
            };
            RegisterClassExW(&wc);

            let mut state = Box::new(Self {
                hwnd: ptr::null_mut(),
                visible: false,
                closing: false,
                last_deactivated_tick: 0,
                open_anim: 0.0,
                toggle_backdrop_t: if settings.clear_taskbar_bg { 1.0 } else { 0.0 },
                toggle_color_t: if settings.color_coded { 1.0 } else { 0.0 },
                toggle_alerts_t: if settings.low_battery_alerts {
                    1.0
                } else {
                    0.0
                },
                toggle_startup_t: if is_startup_enabled() { 1.0 } else { 0.0 },
                target_x: 0,
                target_y: 0,
                dpi_scale: 1.0,
                is_light: false,
                hovered: FlyoutAction::None,
                pressed: FlyoutAction::None,
                tracking_mouse: false,
                zones: Vec::new(),
                on_action: Some(on_action),
                reading: None,
                settings_tab: false,
                names: Vec::new(),
                current_name: String::new(),
                preferred: None,
                connected: false,
                cached_hz: 0,
                cached_dpi: 0,
                slow_receiver: false,
                settings: settings.clone(),
                est_primary: String::new(),
                est_secondary: String::new(),
                sparkline: Vec::new(),
                update_tag: None,
            });

            let title = wide("Mouse Battery");
            // Create WITHOUT WS_EX_TOPMOST so zero always-on-top window exists while closed/gaming
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW,
                cls.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                10,
                10,
                ptr::null_mut(),
                ptr::null_mut(),
                hinst,
                ptr::null_mut(),
            );
            state.hwnd = hwnd;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state.as_mut() as *mut Self as isize);
            state
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sync_data(
        &mut self,
        reading: &Option<BatteryReading>,
        settings: &AppSettings,
        is_light: bool,
        est_primary: &str,
        est_secondary: &str,
        sparkline: &[HistoryPoint],
    ) {
        self.reading = reading.clone();
        self.settings = settings.clone();
        self.is_light = is_light;
        self.est_primary = est_primary.to_string();
        self.est_secondary = est_secondary.to_string();
        self.sparkline = sparkline.to_vec();
        if self.visible {
            self.start_anim_timer();
            self.render();
        }
    }

    pub fn open_above(&mut self, anchor_screen: RECT, dpi_scale: f32) {
        self.dpi_scale = dpi_scale.max(1.0);
        let pad = (Self::shadow_pad() * self.dpi_scale).round() as i32;
        let card_w = (Self::logical_width() * self.dpi_scale).round() as i32;
        let card_h = (self.logical_height() * self.dpi_scale).round() as i32;

        let mut mon_rect = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        unsafe {
            let hmon = MonitorFromRect(&anchor_screen, MONITOR_DEFAULTTONEAREST);
            if !hmon.is_null() {
                let mut mi = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    rcMonitor: RECT::default(),
                    rcWork: RECT::default(),
                    dwFlags: 0,
                };
                if GetMonitorInfoW(hmon, &mut mi) != 0 {
                    mon_rect = mi.rcMonitor;
                }
            }
        }

        let gap = (12.0 * self.dpi_scale).round() as i32;
        let margin = (12.0 * self.dpi_scale).round() as i32;
        let anchor_cx = (anchor_screen.left + anchor_screen.right) / 2;
        let mut cx = anchor_cx - card_w / 2;
        let mut cy = anchor_screen.top - card_h - gap;

        if cx + card_w > mon_rect.right - margin {
            cx = mon_rect.right - card_w - margin;
        }
        if cx < mon_rect.left + margin {
            cx = mon_rect.left + margin;
        }
        if cy < mon_rect.top + margin {
            cy = (anchor_screen.bottom + gap)
                .min(mon_rect.bottom - card_h - margin)
                .max(mon_rect.top + margin);
        }

        self.target_x = cx - pad;
        self.target_y = cy - pad;
        self.visible = true;
        self.closing = false;
        self.open_anim = 0.05;
        self.hovered = FlyoutAction::None;
        self.pressed = FlyoutAction::None;

        self.render();
        unsafe {
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            );
            ShowWindow(self.hwnd, SW_SHOW);
            SetForegroundWindow(self.hwnd);
        }
        self.start_anim_timer();
    }

    pub fn begin_close(&mut self) {
        if !self.visible || self.closing {
            return;
        }
        self.closing = true;
        self.last_deactivated_tick = unsafe { GetTickCount() };
        self.start_anim_timer();
    }

    pub fn recently_closed(&self) -> bool {
        if self.last_deactivated_tick == 0 {
            return false;
        }
        let now = unsafe { GetTickCount() };
        now.wrapping_sub(self.last_deactivated_tick) < 280
    }

    fn start_anim_timer(&self) {
        unsafe {
            SetTimer(self.hwnd, ANIM_TIMER_ID, 16, ptr::null());
        }
    }

    pub fn tick_animation(&mut self) {
        let mut still_animating = false;

        if self.closing {
            self.open_anim = (self.open_anim - 0.16).max(0.0);
            if self.open_anim <= 0.001 {
                self.visible = false;
                self.closing = false;
                unsafe {
                    KillTimer(self.hwnd, ANIM_TIMER_ID);
                    ShowWindow(self.hwnd, SW_HIDE);
                    // Strip WS_EX_TOPMOST immediately when closed so zero always-on-top window exists
                    SetWindowPos(
                        self.hwnd,
                        HWND_NOTOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
                return;
            }
            still_animating = true;
        } else if self.open_anim < 1.0 {
            self.open_anim = (self.open_anim + 0.11).min(1.0);
            if self.open_anim < 1.0 {
                still_animating = true;
            }
        }

        let targets = [
            (
                &mut self.toggle_backdrop_t,
                if self.settings.clear_taskbar_bg {
                    1.0
                } else {
                    0.0
                },
            ),
            (
                &mut self.toggle_color_t,
                if self.settings.color_coded { 1.0 } else { 0.0 },
            ),
            (
                &mut self.toggle_alerts_t,
                if self.settings.low_battery_alerts {
                    1.0
                } else {
                    0.0
                },
            ),
            (
                &mut self.toggle_startup_t,
                if is_startup_enabled() { 1.0 } else { 0.0 },
            ),
        ];
        for (cur, tgt) in targets {
            let diff = tgt - *cur;
            if diff.abs() > 0.01 {
                *cur += diff * 0.34;
                still_animating = true;
            } else {
                *cur = tgt;
            }
        }

        self.render();

        if !still_animating {
            unsafe {
                KillTimer(self.hwnd, ANIM_TIMER_ID);
            }
        }
    }

    pub fn handle_mouse_move(&mut self, px: i32, py: i32) {
        if !self.tracking_mouse {
            self.tracking_mouse = true;
            unsafe {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: self.hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut tme);
            }
        }
        let hit = self.hit_test(px as f32, py as f32);
        if hit != self.hovered {
            self.hovered = hit;
            self.render();
        }
        unsafe {
            let cursor_id = if hit != FlyoutAction::None {
                IDC_HAND
            } else {
                IDC_ARROW
            };
            SetCursor(LoadCursorW(ptr::null_mut(), cursor_id as *const u16));
        }
    }

    pub fn handle_mouse_leave(&mut self) {
        self.tracking_mouse = false;
        if self.hovered != FlyoutAction::None || self.pressed != FlyoutAction::None {
            self.hovered = FlyoutAction::None;
            self.pressed = FlyoutAction::None;
            self.render();
        }
    }

    pub fn handle_lbutton_down(&mut self, px: i32, py: i32) {
        let hit = self.hit_test(px as f32, py as f32);
        if hit != self.pressed {
            self.pressed = hit;
            self.render();
        }
    }

    pub fn handle_lbutton_up(&mut self, px: i32, py: i32) {
        let hit = self.hit_test(px as f32, py as f32);
        let was_pressed = self.pressed;
        self.pressed = FlyoutAction::None;
        if hit != FlyoutAction::None && hit == was_pressed {
            if let Some(cb) = self.on_action {
                cb(hit);
            }
            if hit != FlyoutAction::Quit {
                self.start_anim_timer();
            }
        }
        self.render();
    }

    fn hit_test(&self, px: f32, py: f32) -> FlyoutAction {
        for z in &self.zones {
            if z.contains(px, py) {
                return z.action;
            }
        }
        FlyoutAction::None
    }

    pub fn render(&mut self) {
        let s = self.dpi_scale;
        let pad = Self::shadow_pad() * s;
        let cw = Self::logical_width() * s;
        let ch = self.logical_height() * s;
        let total_w = (cw + pad * 2.0).round() as i32;
        let total_h = (ch + pad * 2.0).round() as i32;

        let Some(canvas) = LayeredCanvas::new(total_w, total_h) else {
            return;
        };
        self.zones.clear();

        let light = self.is_light;

        for i in 0..5 {
            let expand = (5 - i) as f32 * 2.2 * s;
            let alpha = if light { 7 + i * 3 } else { 10 + i * 6 };
            canvas.fill_rounded_rect(
                pad - expand * 0.45,
                pad - expand * 0.15 + 3.0 * s,
                cw + expand * 0.9,
                ch + expand * 0.85,
                16.0 * s + expand * 0.3,
                argb(alpha as u8, 0, 0, 0),
            );
        }

        let (background, card_bg, card_border, fg, muted, pill_track) = if light {
            (
                0xfffafafa, 0xffffffff, 0xffe4e4e7, 0xff18181b, 0xff52525b, 0xffededf0,
            )
        } else {
            (
                0xff09090b, 0xff141416, 0xff2c2c30, 0xfffafafa, 0xffaaaab4, 0xff222225,
            )
        };
        let border_col = card_border;
        canvas.fill_rounded_rect(pad, pad, cw, ch, 15.0 * s, background);
        canvas.draw_rounded_rect(
            pad + 0.5,
            pad + 0.5,
            cw - 1.0,
            ch - 1.0,
            15.0 * s,
            border_col,
            1.0,
        );

        let ix = pad + 16.0 * s;
        let iw = cw - 32.0 * s;

        // ── 1. HERO BATTERY CARD + SPECS + 24H SPARKLINE ────────────────────────
        let seg_y = pad + 16.0 * s;
        let seg_h = 34.0 * s;
        let mut dev_items: Vec<(String, FlyoutAction, bool)> = vec![(
            "Auto".to_string(),
            FlyoutAction::SelectDevice(0),
            self.preferred.is_none(),
        )];
        let overflow = self.names.len() > 3;
        for (i, name) in self
            .names
            .iter()
            .take(if overflow { 2 } else { 3 })
            .enumerate()
        {
            let short = name.strip_prefix("ATK ").unwrap_or(name);
            let limit = if self.names.len() >= 3 { 9 } else { 13 };
            let label = if short.chars().count() > limit {
                format!(
                    "{}...{}",
                    short.chars().take(limit - 5).collect::<String>(),
                    short
                        .chars()
                        .skip(short.chars().count() - 2)
                        .collect::<String>()
                )
            } else {
                short.to_string()
            };
            dev_items.push((
                label,
                FlyoutAction::SelectDevice(i + 1),
                self.preferred == Some(i),
            ));
        }
        if overflow {
            dev_items.push((
                "More".into(),
                FlyoutAction::More,
                self.preferred.is_some_and(|i| i >= 2),
            ));
        }
        self.draw_segmented_bar(
            &canvas,
            ix,
            seg_y,
            iw,
            seg_h,
            &dev_items,
            light,
            pill_track,
            card_border,
            fg,
            muted,
        );

        let hero_y = seg_y + seg_h + 12.0 * s;
        let hero_h = 224.0 * s;
        canvas.fill_rounded_rect(ix, hero_y, iw, hero_h, 12.0 * s, card_bg);
        canvas.draw_rounded_rect(ix, hero_y, iw, hero_h, 12.0 * s, card_border, 1.0);

        let pct = self.reading.as_ref().map(|r| r.percent).unwrap_or(-1);
        let charging = self.reading.as_ref().map(|r| r.charging).unwrap_or(false);
        let awake = self.reading.as_ref().map(|r| r.awake).unwrap_or(false);
        let mv = self.reading.as_ref().map(|r| r.voltage_mv).unwrap_or(0);
        let hz = self
            .reading
            .as_ref()
            .map(|r| r.polling_hz)
            .filter(|&v| v > 0)
            .unwrap_or(self.cached_hz);
        let dpi = self
            .reading
            .as_ref()
            .map(|r| r.dpi)
            .filter(|&v| v > 0)
            .unwrap_or(self.cached_dpi);
        let prod_name = self.current_name.as_str();
        let is_1k_dongle = self.slow_receiver || (hz > 0 && hz < 1000);

        let emblem_x = ix + 14.0 * s;
        let emblem_y = hero_y + 12.0 * s;
        canvas.fill_rounded_rect(
            emblem_x,
            emblem_y,
            24.0 * s,
            24.0 * s,
            7.0 * s,
            if light {
                argb(20, 15, 23, 42)
            } else {
                argb(26, 255, 255, 255)
            },
        );
        canvas.draw_mouse_glyph(
            emblem_x + 7.5 * s,
            emblem_y + 5.0 * s,
            9.0 * s,
            14.0 * s,
            fg,
            1.35 * s,
        );

        canvas.draw_text(
            prod_name,
            emblem_x + 32.0 * s,
            emblem_y,
            iw - 134.0 * s,
            24.0 * s,
            "Segoe UI Semibold",
            13.0 * s,
            false,
            fg,
            0,
        );

        let (st_text, st_fg, st_bg) = if charging {
            (
                "⚡ Charging",
                if light { 0xff047857 } else { 0xff4ade80 },
                argb(34, 34, 197, 94),
            )
        } else if awake && pct >= 0 {
            (
                "● Active",
                if light { 0xff047857 } else { 0xff34d399 },
                argb(30, 16, 185, 129),
            )
        } else if self.connected {
            (
                "☾ Sleeping",
                muted,
                if light {
                    argb(18, 15, 23, 42)
                } else {
                    argb(20, 255, 255, 255)
                },
            )
        } else {
            (
                "Offline",
                if light { 0xffb91c1c } else { 0xfff87171 },
                argb(30, 239, 68, 68),
            )
        };
        let pill_w = 78.0 * s;
        let pill_h = 22.0 * s;
        let pill_x = ix + iw - pill_w - 12.0 * s;
        let pill_y = hero_y + 13.0 * s;
        canvas.fill_rounded_rect(pill_x, pill_y, pill_w, pill_h, 11.0 * s, st_bg);
        canvas.draw_text(
            st_text,
            pill_x,
            pill_y,
            pill_w,
            pill_h,
            "Segoe UI Semibold",
            11.0 * s,
            false,
            st_fg,
            1,
        );

        // Big percentage on left
        let pct_str = if pct >= 0 {
            format!(
                "{}{}%",
                if self.reading.as_ref().is_some_and(|r| r.estimated) {
                    "~"
                } else {
                    ""
                },
                pct
            )
        } else {
            "--%".to_string()
        };
        canvas.draw_text(
            &pct_str,
            ix + 14.0 * s,
            hero_y + 40.0 * s,
            iw - 166.0 * s,
            42.0 * s,
            "Segoe UI Variable Display",
            37.0 * s,
            true,
            fg,
            0,
        );

        // Right column: Voltage + live Polling/DPI badge
        if mv > 0 {
            let v_str = format!("{:.3} V", mv as f64 / 1000.0);
            canvas.draw_text(
                &v_str,
                ix + 132.0 * s,
                hero_y + 42.0 * s,
                iw - 146.0 * s,
                18.0 * s,
                "Segoe UI Semibold",
                12.2 * s,
                false,
                fg,
                2,
            );
        }

        let spec_str = match (hz > 0, dpi > 0) {
            (true, true) => format!("{} Hz  •  {} DPI", hz, dpi),
            (true, false) => format!("{} Hz", hz),
            (false, true) => format!("{} DPI", dpi),
            _ => String::new(),
        };
        if !spec_str.is_empty() {
            let chip_w = 138.0 * s;
            let chip_h = 20.0 * s;
            let chip_x = ix + iw - chip_w - 14.0 * s;
            let chip_y = hero_y + 63.0 * s;
            canvas.fill_rounded_rect(
                chip_x,
                chip_y,
                chip_w,
                chip_h,
                6.0 * s,
                if light {
                    argb(16, 15, 23, 42)
                } else {
                    argb(24, 255, 255, 255)
                },
            );
            canvas.draw_text(
                &spec_str,
                chip_x,
                chip_y,
                chip_w,
                chip_h,
                "Segoe UI Semibold",
                11.0 * s,
                false,
                muted,
                1,
            );
        }

        let bar_x = ix + 14.0 * s;
        let bar_y = hero_y + 92.0 * s;
        let bar_w = iw - 28.0 * s;
        let bar_h = 6.0 * s;
        canvas.fill_rounded_rect(bar_x, bar_y, bar_w, bar_h, 3.0 * s, pill_track);
        let success = if light { 0xff00835d } else { 0xff34d399 };
        let warning = if light { 0xffb45309 } else { 0xfffbbf24 };
        let danger = if light { 0xffb91c1c } else { 0xfff87171 };
        let accent_c2 = if charging || !(0..=45).contains(&pct) {
            success
        } else if pct > self.settings.low_alert_threshold {
            warning
        } else {
            danger
        };
        if pct > 0 {
            let fw = (bar_w * pct as f32 / 100.0).max(bar_h);
            canvas.fill_rounded_rect(bar_x, bar_y, fw, bar_h, 3.0 * s, accent_c2);
        }

        // Estimate timer + Since Charge / Raw USB note
        let est_y = hero_y + 106.0 * s;
        let est_left = if self.est_primary.is_empty() {
            "Learning"
        } else {
            self.est_primary.as_str()
        };
        canvas.draw_text(
            est_left,
            ix + 14.0 * s,
            est_y,
            iw * 0.56 - 16.0 * s,
            18.0 * s,
            "Segoe UI Semibold",
            12.0 * s,
            false,
            if charging { success } else { fg },
            0,
        );
        if !self.est_secondary.is_empty() {
            canvas.draw_text(
                &self.est_secondary,
                ix + iw * 0.56,
                est_y,
                iw * 0.44 - 14.0 * s,
                18.0 * s,
                "Segoe UI",
                11.0 * s,
                false,
                muted,
                2,
            );
        }

        // Mini 24h Sparkline Graph inside Hero Card
        let chart_x = ix + 14.0 * s;
        let chart_y = hero_y + 133.0 * s;
        let chart_w = iw - 28.0 * s;
        let chart_h = 79.0 * s;
        self.draw_sparkline(
            &canvas, chart_x, chart_y, chart_w, chart_h, pct, accent_c2, light, pill_track, muted,
        );

        // ── 2. DPI STAGE SWITCHER + CUSTOM DPI STEP EDITOR CARD ─────────────────
        let tabs_y = hero_y + hero_h + 12.0 * s;
        let panel_y = tabs_y + 46.0 * s;
        let tabs = [("Mouse", false), ("Settings", true)];
        canvas.draw_line(
            ix,
            tabs_y + 34.0 * s,
            ix + iw,
            tabs_y + 34.0 * s,
            card_border,
            1.0,
        );
        for (i, (label, settings)) in tabs.iter().enumerate() {
            let x = ix + i as f32 * iw * 0.5;
            let active = self.settings_tab == *settings;
            let action = FlyoutAction::ShowSettings(*settings);
            canvas.draw_text(
                label,
                x,
                tabs_y,
                iw * 0.5,
                32.0 * s,
                "Segoe UI Semibold",
                13.0 * s,
                false,
                if active || self.hovered == action {
                    fg
                } else {
                    muted
                },
                1,
            );
            if active {
                canvas.fill_rounded_rect(x, tabs_y + 33.0 * s, iw * 0.5, 2.0 * s, s, fg);
            }
            self.zones.push(HitZone {
                x,
                y: tabs_y,
                w: iw * 0.5,
                h: 34.0 * s,
                action,
            });
        }
        if !self.settings_tab {
            let dpi_card_y = panel_y;
            let dpi_card_h = 76.0 * s;
            canvas.fill_rounded_rect(ix, dpi_card_y, iw, dpi_card_h, 12.0 * s, card_bg);
            canvas.draw_rounded_rect(ix, dpi_card_y, iw, dpi_card_h, 12.0 * s, card_border, 1.0);

            let dpi_y = dpi_card_y + 6.0 * s;
            let dpi_h = 30.0 * s;
            canvas.draw_text(
                "DPI",
                ix + 10.0 * s,
                dpi_y,
                34.0 * s,
                dpi_h,
                "Segoe UI Semibold",
                11.8 * s,
                false,
                muted,
                0,
            );
            let default_stages = [];
            let (stages_slice, active_stage): (&[u32], usize) = match self.reading.as_ref() {
                Some(r) if !r.dpi_stages.is_empty() => (&r.dpi_stages, r.dpi_stage_idx),
                _ => (&default_stages, 99),
            };
            let dpi_enabled = awake && !stages_slice.is_empty();
            let dpi_items: Vec<(String, FlyoutAction, bool)> = stages_slice
                .iter()
                .take(6)
                .enumerate()
                .map(|(i, &val)| {
                    (
                        val.to_string(),
                        FlyoutAction::SetDpiStage(i),
                        i == active_stage,
                    )
                })
                .collect();
            if !dpi_enabled {
                canvas.draw_text(
                    if awake {
                        "Unavailable"
                    } else {
                        "Connect to adjust"
                    },
                    ix + 46.0 * s,
                    dpi_y,
                    iw - 52.0 * s,
                    dpi_h,
                    "Segoe UI",
                    12.0 * s,
                    false,
                    fg,
                    1,
                );
            } else {
                self.draw_segmented_bar(
                    &canvas,
                    ix + 46.0 * s,
                    dpi_y,
                    iw - 52.0 * s,
                    dpi_h,
                    &dpi_items,
                    light,
                    pill_track,
                    card_border,
                    fg,
                    muted,
                );
            }
            // Second row inside DPI card: custom value editor (-100 / -50 / active DPI / +50 / +100)
            let edit_y = dpi_y + dpi_h + 6.0 * s;
            let edit_h = 28.0 * s;
            let btn_w = 46.0 * s;
            let gap_b = 5.0 * s;
            let x0 = ix + 8.0 * s;
            self.draw_glass_button(
                &canvas,
                x0,
                edit_y,
                btn_w,
                edit_h,
                7.5 * s,
                "-100",
                11.0 * s,
                FlyoutAction::AdjustDpi(-100),
                false,
                false,
                light,
                fg,
                card_border,
            );
            self.draw_glass_button(
                &canvas,
                x0 + btn_w + gap_b,
                edit_y,
                btn_w,
                edit_h,
                7.5 * s,
                "-50",
                11.0 * s,
                FlyoutAction::AdjustDpi(-50),
                false,
                false,
                light,
                fg,
                card_border,
            );

            let rx1 = ix + iw - 8.0 * s - btn_w;
            let rx0 = rx1 - gap_b - btn_w;
            self.draw_glass_button(
                &canvas,
                rx0,
                edit_y,
                btn_w,
                edit_h,
                7.5 * s,
                "+50",
                11.0 * s,
                FlyoutAction::AdjustDpi(50),
                false,
                false,
                light,
                fg,
                card_border,
            );
            self.draw_glass_button(
                &canvas,
                rx1,
                edit_y,
                btn_w,
                edit_h,
                7.5 * s,
                "+100",
                11.0 * s,
                FlyoutAction::AdjustDpi(100),
                false,
                false,
                light,
                fg,
                card_border,
            );

            let mid_x = x0 + (btn_w + gap_b) * 2.0;
            let mid_w = (rx0 - gap_b - mid_x).max(40.0 * s);
            let cur_dpi_txt = if dpi > 0 {
                format!("{} DPI", dpi)
            } else {
                "-- DPI".to_string()
            };
            canvas.draw_text(
                &cur_dpi_txt,
                mid_x,
                edit_y,
                mid_w,
                edit_h,
                "Segoe UI Semibold",
                12.2 * s,
                false,
                fg,
                1,
            );

            // ── 3. HARDWARE POLLING RATE SWITCHER ───────────────────────────────────
            let poll_y = dpi_card_y + dpi_card_h + 10.0 * s;
            let poll_h = 34.0 * s;
            canvas.draw_text(
                "Polling",
                ix + 4.0 * s,
                poll_y,
                56.0 * s,
                poll_h,
                "Segoe UI",
                12.0 * s,
                false,
                muted,
                0,
            );
            let poll_items: Vec<(String, FlyoutAction, bool)> = if is_1k_dongle {
                vec![
                    (
                        "125".to_string(),
                        FlyoutAction::SetPollingHz(125),
                        hz == 125,
                    ),
                    (
                        "250".to_string(),
                        FlyoutAction::SetPollingHz(250),
                        hz == 250,
                    ),
                    (
                        "500".to_string(),
                        FlyoutAction::SetPollingHz(500),
                        hz == 500,
                    ),
                    (
                        "1K".to_string(),
                        FlyoutAction::SetPollingHz(1000),
                        hz == 1000,
                    ),
                ]
            } else {
                vec![
                    (
                        "1K".to_string(),
                        FlyoutAction::SetPollingHz(1000),
                        hz == 1000,
                    ),
                    (
                        "2K".to_string(),
                        FlyoutAction::SetPollingHz(2000),
                        hz == 2000,
                    ),
                    (
                        "4K".to_string(),
                        FlyoutAction::SetPollingHz(4000),
                        hz == 4000,
                    ),
                    (
                        "8K".to_string(),
                        FlyoutAction::SetPollingHz(8000),
                        hz == 8000,
                    ),
                ]
            };
            self.draw_segmented_bar(
                &canvas,
                ix + 62.0 * s,
                poll_y,
                iw - 62.0 * s,
                poll_h,
                &poll_items,
                light,
                pill_track,
                card_border,
                fg,
                muted,
            );

            // ── 4. SEGMENTED DEVICE PILL BAR ────────────────────────────────────────
            if !dpi_enabled || !awake || hz == 0 {
                self.zones.retain(|z| match z.action {
                    FlyoutAction::SetDpiStage(_) | FlyoutAction::AdjustDpi(_) => dpi_enabled,
                    FlyoutAction::SetPollingHz(_) => awake && hz > 0,
                    _ => true,
                });
                let dim = if light {
                    argb(90, 245, 245, 245)
                } else {
                    argb(85, 15, 16, 20)
                };
                if !dpi_enabled {
                    canvas.fill_rounded_rect(ix, dpi_card_y, iw, dpi_card_h, 12.0 * s, dim);
                }
                if !awake || hz == 0 {
                    canvas.fill_rounded_rect(ix, poll_y, iw, poll_h, 10.0 * s, dim);
                }
            }
            let thr_y = poll_y + poll_h + 10.0 * s;
            let thr_h = 34.0 * s;
            canvas.draw_text(
                "Low battery",
                ix + 4.0 * s,
                thr_y,
                92.0 * s,
                thr_h,
                "Segoe UI",
                12.0 * s,
                false,
                muted,
                0,
            );
            let thr_items = vec![
                (
                    "15%".to_string(),
                    FlyoutAction::SetThreshold(15),
                    self.settings.low_alert_threshold == 15,
                ),
                (
                    "20%".to_string(),
                    FlyoutAction::SetThreshold(20),
                    self.settings.low_alert_threshold == 20,
                ),
                (
                    "25%".to_string(),
                    FlyoutAction::SetThreshold(25),
                    self.settings.low_alert_threshold == 25,
                ),
                (
                    "30%".to_string(),
                    FlyoutAction::SetThreshold(30),
                    self.settings.low_alert_threshold == 30,
                ),
            ];
            self.draw_segmented_bar(
                &canvas,
                ix + 96.0 * s,
                thr_y,
                iw - 96.0 * s,
                thr_h,
                &thr_items,
                light,
                pill_track,
                card_border,
                fg,
                muted,
            );

        // ── 5. MODERN TOGGLE ROWS CARD ──────────────────────────────────────────
        } else {
            let style_y = panel_y;
            let style_h = 34.0 * s;
            let style_items = vec![
                (
                    "Number + bar".to_string(),
                    FlyoutAction::SetTrayStyle(0),
                    self.settings.tray_style == 0,
                ),
                (
                    "Battery icon".to_string(),
                    FlyoutAction::SetTrayStyle(1),
                    self.settings.tray_style == 1,
                ),
            ];
            self.draw_segmented_bar(
                &canvas,
                ix,
                style_y,
                iw,
                style_h,
                &style_items,
                light,
                pill_track,
                card_border,
                fg,
                muted,
            );

            let tog_y = style_y + style_h + 10.0 * s;
            let row_h = 29.0 * s;
            let tog_h = row_h * 4.0 + 4.0 * s;
            canvas.fill_rounded_rect(ix, tog_y, iw, tog_h, 12.0 * s, card_bg);
            canvas.draw_rounded_rect(ix, tog_y, iw, tog_h, 12.0 * s, card_border, 1.0);

            let alert_label = format!(
                "Battery alerts (≤ {}% & 100%)",
                self.settings.low_alert_threshold
            );
            let toggles = [
                (
                    "Taskbar backdrop".to_string(),
                    self.toggle_backdrop_t,
                    FlyoutAction::ToggleBackdrop,
                ),
                (
                    "Battery colors".to_string(),
                    self.toggle_color_t,
                    FlyoutAction::ToggleColor,
                ),
                (
                    alert_label,
                    self.toggle_alerts_t,
                    FlyoutAction::ToggleAlerts,
                ),
                (
                    "Start with Windows".to_string(),
                    self.toggle_startup_t,
                    FlyoutAction::ToggleStartup,
                ),
            ];

            for (i, (label, anim_t, act)) in toggles.iter().enumerate() {
                let ry = tog_y + 2.0 * s + row_h * (i as f32);
                if self.hovered == *act {
                    canvas.fill_rounded_rect(
                        ix + 4.0 * s,
                        ry + 1.0 * s,
                        iw - 8.0 * s,
                        row_h - 2.0 * s,
                        8.0 * s,
                        if light {
                            argb(14, 15, 23, 42)
                        } else {
                            argb(16, 255, 255, 255)
                        },
                    );
                }

                canvas.draw_text(
                    label,
                    ix + 14.0 * s,
                    ry,
                    iw - 76.0 * s,
                    row_h,
                    "Segoe UI",
                    12.5 * s,
                    false,
                    fg,
                    0,
                );

                let sw = 32.0 * s;
                let sh = 18.0 * s;
                let sx = ix + iw - sw - 14.0 * s;
                let sy = ry + (row_h - sh) * 0.5;
                let off = if light { 215.0 } else { 62.0 };
                let on = if light { 24.0 } else { 244.0 };
                let track = lerp(off, on, *anim_t) as u8;
                canvas.fill_rounded_rect(sx, sy, sw, sh, sh * 0.5, argb(255, track, track, track));
                let knob_d = 14.0 * s;
                let knob_x = lerp(sx + 2.0 * s, sx + sw - knob_d - 2.0 * s, *anim_t);
                let knob_y = sy + (sh - knob_d) * 0.5;
                canvas.fill_ellipse(
                    knob_x,
                    knob_y,
                    knob_d,
                    knob_d,
                    if light { 0xffffffff } else { 0xff18181b },
                );

                if i < 3 {
                    canvas.draw_line(
                        ix + 14.0 * s,
                        ry + row_h,
                        ix + iw - 14.0 * s,
                        ry + row_h,
                        if light {
                            argb(16, 15, 23, 42)
                        } else {
                            argb(14, 255, 255, 255)
                        },
                        1.0,
                    );
                }

                self.zones.push(HitZone {
                    x: ix + 4.0 * s,
                    y: ry,
                    w: iw - 8.0 * s,
                    h: row_h,
                    action: *act,
                });
            }

            // ── 6. OPTIONAL UPDATE BANNER + FOOTER ACTIONS ──────────────────────────
        }
        let mut foot_y = panel_y + 176.0 * s;
        if let Some(tag) = self.update_tag.clone() {
            let upd_h = 34.0 * s;
            let upd_label = format!("Update {} available  ↗", tag);
            let hovered = self.hovered == FlyoutAction::OpenUpdate;
            let pressed = self.pressed == FlyoutAction::OpenUpdate;
            let bg = argb(
                if pressed {
                    74
                } else if hovered {
                    58
                } else {
                    40
                },
                56,
                189,
                248,
            );
            let txt = if light {
                argb(255, 3, 105, 161)
            } else {
                argb(255, 125, 211, 252)
            };
            canvas.fill_rounded_rect(ix, foot_y, iw, upd_h, 10.0 * s, bg);
            canvas.draw_rounded_rect(ix, foot_y, iw, upd_h, 10.0 * s, argb(72, 56, 189, 248), 1.0);
            canvas.draw_text(
                &upd_label,
                ix,
                foot_y,
                iw,
                upd_h,
                "Segoe UI Semibold",
                12.2 * s,
                false,
                txt,
                1,
            );
            self.zones.push(HitZone {
                x: ix,
                y: foot_y,
                w: iw,
                h: upd_h,
                action: FlyoutAction::OpenUpdate,
            });
            foot_y += upd_h + 10.0 * s;
        }

        let foot_h = 34.0 * s;
        let ref_w = iw * 0.62;
        let quit_w = iw - ref_w - 8.0 * s;

        self.draw_glass_button(
            &canvas,
            ix,
            foot_y,
            ref_w,
            foot_h,
            10.0 * s,
            "Refresh",
            12.5 * s,
            FlyoutAction::Refresh,
            true,
            false,
            light,
            fg,
            card_border,
        );
        self.draw_glass_button(
            &canvas,
            ix + ref_w + 8.0 * s,
            foot_y,
            quit_w,
            foot_h,
            10.0 * s,
            "Quit",
            12.5 * s,
            FlyoutAction::Quit,
            false,
            true,
            light,
            fg,
            card_border,
        );

        let eased = ease_out_cubic(self.open_anim);
        let slide_y = ((1.0 - eased) * 14.0 * s).round() as i32;
        let alpha = (eased * 255.0).round().clamp(1.0, 255.0) as u8;

        canvas.commit(self.hwnd, self.target_x, self.target_y + slide_y, alpha);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_sparkline(
        &self,
        canvas: &LayeredCanvas,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        cur_pct: i32,
        line_col: u32,
        light: bool,
        track_bg: u32,
        muted: u32,
    ) {
        let s = self.dpi_scale;
        canvas.fill_rounded_rect(x, y, w, h, 8.0 * s, track_bg);

        let gx = x + 8.0 * s;
        let gy = y + 21.0 * s;
        let gw = w - 16.0 * s;
        let gh = h - 28.0 * s;

        // Subtle mid gridline (50%)
        let grid_col = if light {
            argb(18, 15, 23, 42)
        } else {
            argb(16, 255, 255, 255)
        };
        if !self.sparkline.is_empty() {
            canvas.draw_line(gx, gy + gh * 0.5, gx + gw, gy + gh * 0.5, grid_col, 1.0);
        }

        // Header micro-labels
        canvas.draw_text(
            "Battery history  ·  24h",
            gx,
            y + 2.0 * s,
            gw * 0.65,
            12.0 * s,
            "Segoe UI",
            11.0 * s,
            false,
            muted,
            0,
        );

        // Build plotted polyline points
        let mut pts: Vec<PointF> = Vec::new();
        if self.sparkline.len() >= 2 {
            let t_min = self.sparkline.first().unwrap().epoch;
            let t_max = self.sparkline.last().unwrap().epoch.max(t_min + 1);
            let span = (t_max - t_min) as f32;
            for p in &self.sparkline {
                let frac_x = ((p.epoch - t_min) as f32 / span).clamp(0.0, 1.0);
                let frac_y = (p.pct.clamp(0, 100) as f32) / 100.0;
                pts.push(PointF {
                    x: gx + frac_x * gw,
                    y: gy + (1.0 - frac_y) * gh,
                });
            }
            let min_p = self.sparkline.iter().map(|p| p.pct).min().unwrap_or(0);
            let max_p = self.sparkline.iter().map(|p| p.pct).max().unwrap_or(100);
            let range_txt = format!("{}% – {}%", min_p, max_p);
            canvas.draw_text(
                &range_txt,
                gx + gw * 0.5,
                y + 2.0 * s,
                gw * 0.5,
                12.0 * s,
                "Segoe UI",
                11.0 * s,
                false,
                muted,
                2,
            );
        } else if cur_pct >= 0 && !self.sparkline.is_empty() {
            let fy = (cur_pct.clamp(0, 100) as f32) / 100.0;
            let py = gy + (1.0 - fy) * gh;
            canvas.fill_ellipse(gx + gw - 2.0 * s, py - 2.0 * s, 4.0 * s, 4.0 * s, line_col);
            canvas.draw_text(
                "Tracking...",
                gx + gw * 0.5,
                y + 2.0 * s,
                gw * 0.5,
                12.0 * s,
                "Segoe UI",
                11.0 * s,
                false,
                muted,
                2,
            );
        }

        if self.sparkline.is_empty() {
            canvas.draw_text(
                "No recent readings",
                gx,
                gy,
                gw,
                gh,
                "Segoe UI",
                11.5 * s,
                false,
                muted,
                1,
            );
        }
        if pts.len() >= 2 {
            // Soft area fill under curve
            let mut poly = Vec::with_capacity(pts.len() + 2);
            poly.extend_from_slice(&pts);
            poly.push(PointF {
                x: pts.last().unwrap().x,
                y: gy + gh,
            });
            poly.push(PointF {
                x: pts.first().unwrap().x,
                y: gy + gh,
            });
            let r = ((line_col >> 16) & 0xFF) as u8;
            let g = ((line_col >> 8) & 0xFF) as u8;
            let b = (line_col & 0xFF) as u8;
            canvas.fill_polygon_grad(&poly, gy, gy + gh, argb(72, r, g, b), argb(4, r, g, b));
            canvas.draw_polyline(&pts, line_col, 1.8 * s);

            // Glowing live end dot
            let last = *pts.last().unwrap();
            canvas.fill_ellipse(
                last.x - 4.0 * s,
                last.y - 4.0 * s,
                8.0 * s,
                8.0 * s,
                argb(65, r, g, b),
            );
            canvas.fill_ellipse(
                last.x - 2.2 * s,
                last.y - 2.2 * s,
                4.4 * s,
                4.4 * s,
                line_col,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_segmented_bar(
        &mut self,
        canvas: &LayeredCanvas,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        items: &[(String, FlyoutAction, bool)],
        light: bool,
        pill_track: u32,
        card_border: u32,
        fg: u32,
        muted: u32,
    ) {
        let s = self.dpi_scale;
        canvas.fill_rounded_rect(x, y, w, h, 10.0 * s, pill_track);
        let seg_pad = 3.0 * s;
        let item_w = (w - seg_pad * 2.0) / (items.len().max(1) as f32);

        for (idx, (label, act, selected)) in items.iter().enumerate() {
            let ox = x + seg_pad + item_w * (idx as f32);
            let oy = y + seg_pad;
            let oh = h - seg_pad * 2.0;
            let hovered = self.hovered == *act;

            if *selected {
                let sel_bg = if light {
                    argb(245, 255, 255, 255)
                } else {
                    argb(255, 63, 63, 70)
                };
                canvas.fill_rounded_rect(ox, oy, item_w, oh, 7.5 * s, sel_bg);
                canvas.draw_rounded_rect(ox, oy, item_w, oh, 7.5 * s, card_border, 1.0);
            } else if hovered {
                let hov_bg = if light {
                    argb(18, 15, 23, 42)
                } else {
                    argb(18, 255, 255, 255)
                };
                canvas.fill_rounded_rect(ox, oy, item_w, oh, 7.5 * s, hov_bg);
            }

            let long_labels = items.iter().any(|(l, _, _)| l.chars().count() > 5);
            let font_sz = if items.len() >= 4 && long_labels {
                10.6 * s
            } else {
                11.8 * s
            };
            canvas.draw_text(
                label,
                ox,
                oy,
                item_w,
                oh,
                if *selected {
                    "Segoe UI Semibold"
                } else {
                    "Segoe UI"
                },
                font_sz,
                false,
                if *selected { fg } else { muted },
                1,
            );
            self.zones.push(HitZone {
                x: ox,
                y: oy,
                w: item_w,
                h: oh,
                action: *act,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_glass_button(
        &mut self,
        canvas: &LayeredCanvas,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        label: &str,
        font_px: f32,
        act: FlyoutAction,
        accent: bool,
        danger: bool,
        light: bool,
        fg: u32,
        border: u32,
    ) {
        let hovered = self.hovered == act;
        let pressed = self.pressed == act;

        let (bg, txt) = if accent {
            let color = if light {
                if hovered {
                    0xff363639
                } else {
                    0xff18181b
                }
            } else if hovered {
                0xffdedee1
            } else {
                0xfffafafa
            };
            (color, if light { 0xffffffff } else { 0xff18181b })
        } else if danger && hovered {
            (
                argb(if pressed { 65 } else { 44 }, 239, 68, 68),
                if light { 0xffb91c1c } else { 0xfffca5a5 },
            )
        } else {
            let bg = if light {
                argb(
                    if pressed {
                        34
                    } else if hovered {
                        22
                    } else {
                        12
                    },
                    15,
                    23,
                    42,
                )
            } else {
                argb(
                    if pressed {
                        44
                    } else if hovered {
                        30
                    } else {
                        18
                    },
                    255,
                    255,
                    255,
                )
            };
            (bg, fg)
        };

        canvas.fill_rounded_rect(x, y, w, h, r, bg);
        canvas.draw_rounded_rect(x, y, w, h, r, if accent { bg } else { border }, 1.0);
        canvas.draw_text(
            label,
            x,
            y,
            w,
            h,
            "Segoe UI Semibold",
            font_px,
            false,
            txt,
            1,
        );

        self.zones.push(HitZone {
            x,
            y,
            w,
            h,
            action: act,
        });
    }
}
