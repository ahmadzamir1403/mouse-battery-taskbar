use std::env;
use std::fs;
use std::path::PathBuf;

use crate::win32::*;

const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const APP_REG_NAME: &str = "MouseBatteryTaskbar";

#[derive(Clone, Debug)]
pub struct AppSettings {
    pub offset_x: i32,
    pub color_coded: bool,
    pub show_mouse_icon: bool,
    pub tray_style: i32, // 0 = Number + Bar, 1 = Battery Icon
    pub clear_taskbar_bg: bool, // Subtle dark glass pill backing for transparent/clear taskbars
    pub low_battery_alerts: bool, // Native Windows toast at <= threshold, <= 10%, and 100% full
    pub low_alert_threshold: i32, // 15, 20, 25, or 30
    pub preferred_device: String,
    pub last_percent: i32,
    pub last_charging: bool,
    pub last_voltage_mv: i32,
    pub last_polling_hz: u32,
    pub last_dpi: u32,
    pub last_device_key: String,
    pub last_product_name: String,
    pub last_updated_epoch: u64,
    pub learned_drain_pct_per_hr: f32, // 0.0 = not yet learned (use polling-rate prior)
    pub pre_charge_pct: i32,           // True unplugged % captured right before plugging in
    pub pre_charge_mv: i32,            // True unplugged mV captured right before plugging in
    pub charge_mv_spike: i32,          // Measured USB internal-resistance mV jump while charging
    pub charge_start_epoch: u64,       // Epoch seconds when current charging session began
    pub last_unplug_epoch: u64,        // Epoch seconds when mouse was last unplugged
    pub last_full_charge_epoch: u64,   // Epoch seconds when mouse last reached full charge
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            offset_x: 0,
            color_coded: true,
            show_mouse_icon: false,
            tray_style: 0,
            clear_taskbar_bg: true,
            low_battery_alerts: true,
            low_alert_threshold: 20,
            preferred_device: String::new(),
            last_percent: -1,
            last_charging: false,
            last_voltage_mv: 0,
            last_polling_hz: 0,
            last_dpi: 0,
            last_device_key: String::new(),
            last_product_name: String::new(),
            last_updated_epoch: 0,
            learned_drain_pct_per_hr: 0.0,
            pre_charge_pct: -1,
            pre_charge_mv: 0,
            charge_mv_spike: 0,
            charge_start_epoch: 0,
            last_unplug_epoch: 0,
            last_full_charge_epoch: 0,
        }
    }
}

impl AppSettings {
    pub fn dir_path() -> PathBuf {
        let base = env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".to_string());
        PathBuf::from(base).join("MouseBatteryTaskbar")
    }

    pub fn file_path() -> PathBuf {
        Self::dir_path().join("settings.cfg")
    }

    pub fn load() -> Self {
        let mut s = Self::default();
        if let Ok(content) = fs::read_to_string(Self::file_path()) {
            for line in content.lines() {
                if let Some((k, v)) = line.split_once('=') {
                    let k = k.trim();
                    let v = v.trim();
                    match k {
                        "OffsetX" => {
                            if let Ok(n) = v.parse() {
                                s.offset_x = n;
                            }
                        }
                        "ColorCodedIcon" => {
                            if let Ok(b) = v.to_lowercase().parse() {
                                s.color_coded = b;
                            }
                        }
                        "ShowMouseGlyph" => {
                            if let Ok(b) = v.to_lowercase().parse() {
                                s.show_mouse_icon = b;
                            }
                        }
                        "TrayStyle" => {
                            if let Ok(n) = v.parse() {
                                s.tray_style = n;
                            }
                        }
                        "ClearTaskbarBg" => {
                            if let Ok(b) = v.to_lowercase().parse() {
                                s.clear_taskbar_bg = b;
                            }
                        }
                        "LowBatteryAlerts" => {
                            if let Ok(b) = v.to_lowercase().parse() {
                                s.low_battery_alerts = b;
                            }
                        }
                        "LowAlertThreshold" => {
                            if let Ok(n) = v.parse::<i32>() {
                                if matches!(n, 15 | 20 | 25 | 30) {
                                    s.low_alert_threshold = n;
                                }
                            }
                        }
                        "PreferredDeviceKey" => s.preferred_device = v.to_string(),
                        "LastPercent" => {
                            if let Ok(n) = v.parse() {
                                s.last_percent = n;
                            }
                        }
                        "LastCharging" => {
                            if let Ok(b) = v.to_lowercase().parse() {
                                s.last_charging = b;
                            }
                        }
                        "LastVoltageMv" => {
                            if let Ok(n) = v.parse() {
                                s.last_voltage_mv = n;
                            }
                        }
                        "LastPollingHz" => {
                            if let Ok(n) = v.parse() {
                                s.last_polling_hz = n;
                            }
                        }
                        "LastDpi" => {
                            if let Ok(n) = v.parse() {
                                s.last_dpi = n;
                            }
                        }
                        "LastDeviceKey" => s.last_device_key = v.to_string(),
                        "LastProductName" => s.last_product_name = v.to_string(),
                        "LastUpdatedEpoch" => {
                            if let Ok(n) = v.parse() {
                                s.last_updated_epoch = n;
                            }
                        }
                        "LearnedDrainPctPerHr" => {
                            if let Ok(f) = v.parse() {
                                s.learned_drain_pct_per_hr = f;
                            }
                        }
                        "PreChargePct" => {
                            if let Ok(n) = v.parse() {
                                s.pre_charge_pct = n;
                            }
                        }
                        "PreChargeMv" => {
                            if let Ok(n) = v.parse() {
                                s.pre_charge_mv = n;
                            }
                        }
                        "ChargeMvSpike" => {
                            if let Ok(n) = v.parse() {
                                s.charge_mv_spike = n;
                            }
                        }
                        "ChargeStartEpoch" => {
                            if let Ok(n) = v.parse() {
                                s.charge_start_epoch = n;
                            }
                        }
                        "LastUnplugEpoch" => {
                            if let Ok(n) = v.parse() {
                                s.last_unplug_epoch = n;
                            }
                        }
                        "LastFullChargeEpoch" => {
                            if let Ok(n) = v.parse() {
                                s.last_full_charge_epoch = n;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        s
    }

    pub fn save(&self) {
        let _ = fs::create_dir_all(Self::dir_path());
        let text = format!(
            "OffsetX={}\nColorCodedIcon={}\nShowMouseGlyph={}\nTrayStyle={}\nClearTaskbarBg={}\nLowBatteryAlerts={}\nLowAlertThreshold={}\nPreferredDeviceKey={}\nLastPercent={}\nLastCharging={}\nLastVoltageMv={}\nLastPollingHz={}\nLastDpi={}\nLastDeviceKey={}\nLastProductName={}\nLastUpdatedEpoch={}\nLearnedDrainPctPerHr={:.3}\nPreChargePct={}\nPreChargeMv={}\nChargeMvSpike={}\nChargeStartEpoch={}\nLastUnplugEpoch={}\nLastFullChargeEpoch={}\n",
            self.offset_x,
            self.color_coded,
            self.show_mouse_icon,
            self.tray_style,
            self.clear_taskbar_bg,
            self.low_battery_alerts,
            self.low_alert_threshold,
            self.preferred_device,
            self.last_percent,
            self.last_charging,
            self.last_voltage_mv,
            self.last_polling_hz,
            self.last_dpi,
            self.last_device_key,
            self.last_product_name,
            self.last_updated_epoch,
            self.learned_drain_pct_per_hr,
            self.pre_charge_pct,
            self.pre_charge_mv,
            self.charge_mv_spike,
            self.charge_start_epoch,
            self.last_unplug_epoch,
            self.last_full_charge_epoch
        );
        let _ = fs::write(Self::file_path(), text);
    }
}

pub fn is_light_taskbar() -> bool {
    unsafe {
        let sub = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
        let val = wide("SystemUsesLightTheme");
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return false;
        }
        let mut data: u32 = 0;
        let mut size: u32 = 4;
        let mut kind: u32 = 0;
        let ok = RegQueryValueExW(
            hkey,
            val.as_ptr(),
            std::ptr::null_mut(),
            &mut kind,
            &mut data as *mut u32 as *mut u8,
            &mut size,
        ) == 0;
        RegCloseKey(hkey);
        ok && kind == REG_DWORD && data != 0
    }
}

pub fn is_startup_enabled() -> bool {
    unsafe {
        let sub = wide(RUN_SUBKEY);
        let val = wide(APP_REG_NAME);
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return false;
        }
        let mut size: u32 = 0;
        let ok = RegQueryValueExW(
            hkey,
            val.as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        ) == 0;
        RegCloseKey(hkey);
        ok && size > 2
    }
}

pub fn set_startup_enabled(enable: bool) {
    unsafe {
        let sub = wide(RUN_SUBKEY);
        let val = wide(APP_REG_NAME);
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_SET_VALUE, &mut hkey) != 0 {
            return;
        }
        if enable {
            if let Ok(exe) = env::current_exe() {
                let quoted = format!("\"{}\"", exe.display());
                let w = wide(&quoted);
                RegSetValueExW(
                    hkey,
                    val.as_ptr(),
                    0,
                    REG_SZ,
                    w.as_ptr() as *const u8,
                    (w.len() * 2) as u32,
                );
            }
        } else {
            RegDeleteValueW(hkey, val.as_ptr());
        }
        RegCloseKey(hkey);
    }
}

/// Auto-promotes our own system tray icon in Windows 11's NotifyIconSettings
/// so it appears directly to the right of the "^" arrow (between "^" and Ethernet/Volume).
pub fn promote_own_tray_icon() {
    unsafe {
        let root_sub = wide("Control Panel\\NotifyIconSettings");
        let mut hroot: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            root_sub.as_ptr(),
            0,
            KEY_READ | KEY_ENUMERATE_SUB_KEYS,
            &mut hroot,
        ) != 0
        {
            return;
        }

        let mut idx = 0u32;
        let exe_val_name = wide("ExecutablePath");
        let promoted_name = wide("IsPromoted");

        loop {
            let mut name_buf = [0u16; 128];
            let mut name_len = name_buf.len() as u32;
            let res = RegEnumKeyExW(
                hroot,
                idx,
                name_buf.as_mut_ptr(),
                &mut name_len,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            if res != 0 {
                break;
            }
            idx += 1;

            let sub_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            let full_sub = wide(&format!("Control Panel\\NotifyIconSettings\\{}", sub_name));
            let mut hsub: HKEY = std::ptr::null_mut();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                full_sub.as_ptr(),
                0,
                KEY_READ | KEY_SET_VALUE,
                &mut hsub,
            ) != 0
            {
                continue;
            }

            let mut data_buf = [0u8; 1024];
            let mut data_len = data_buf.len() as u32;
            let mut kind = 0u32;
            if RegQueryValueExW(
                hsub,
                exe_val_name.as_ptr(),
                std::ptr::null_mut(),
                &mut kind,
                data_buf.as_mut_ptr(),
                &mut data_len,
            ) == 0
                && kind == REG_SZ
                && data_len >= 4
            {
                let u16s: Vec<u16> = data_buf[..data_len as usize]
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .take_while(|&c| c != 0)
                    .collect();
                let exe_str = String::from_utf16_lossy(&u16s).to_ascii_lowercase();
                if exe_str.contains("mousebatterytaskbar.exe") {
                    let one: u32 = 1;
                    RegSetValueExW(
                        hsub,
                        promoted_name.as_ptr(),
                        0,
                        REG_DWORD,
                        &one as *const u32 as *const u8,
                        4,
                    );
                }
            }
            RegCloseKey(hsub);
        }

        RegCloseKey(hroot);
    }
}
