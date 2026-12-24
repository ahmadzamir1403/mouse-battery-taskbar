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
    pub tray_style: i32,          // 0 = Number + Bar, 1 = Battery Icon
    pub clear_taskbar_bg: bool,   // Subtle dark glass pill backing for transparent/clear taskbars
    pub low_battery_alerts: bool, // Native Windows toast at <= threshold, <= 10%, and 100% full
    pub low_alert_threshold: i32, // 15, 20, 25, or 30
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
        }
    }
}

impl AppSettings {
    pub fn dir_path() -> PathBuf {
        let base = env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".to_string());
        PathBuf::from(base).join("MouseBatteryTaskbar")
    }

    pub fn file_path() -> PathBuf {
        Self::dir_path().join("appearance.cfg")
    }

    pub fn load() -> Self {
        let mut s = Self::default();
        if let Ok(content) = fs::read_to_string(Self::file_path())
            .or_else(|_| fs::read_to_string(Self::dir_path().join("settings.cfg")))
        {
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
            "OffsetX={}\nColorCodedIcon={}\nShowMouseGlyph={}\nTrayStyle={}\nClearTaskbarBg={}\nLowBatteryAlerts={}\nLowAlertThreshold={}\n",
            self.offset_x, self.color_coded, self.show_mouse_icon, self.tray_style,
            self.clear_taskbar_bg, self.low_battery_alerts, self.low_alert_threshold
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
