//! Lightweight rotating troubleshooting log (`%LocalAppData%\MouseBatteryTaskbar\app.log`).
//! Auto-rotates at 256 KB so disk usage stays tiny while keeping full diagnostics for
//! HID polls, profiles, DPI/polling writes, and alerts.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::ptr;

use crate::settings::AppSettings;
use crate::win32::*;

const MAX_LOG_BYTES: u64 = 256 * 1024;

#[repr(C)]
#[allow(non_snake_case)]
struct SYSTEMTIME {
    wYear: u16,
    wMonth: u16,
    wDayOfWeek: u16,
    wDay: u16,
    wHour: u16,
    wMinute: u16,
    wSecond: u16,
    wMilliseconds: u16,
}

#[link(name = "kernel32")]
extern "system" {
    fn SystemTimeToFileTime(utc: *const SYSTEMTIME, file: *mut u64) -> i32;
    fn TzSpecificLocalTimeToSystemTime(
        zone: *const std::ffi::c_void,
        local: *const SYSTEMTIME,
        utc: *mut SYSTEMTIME,
    ) -> i32;
    fn FileTimeToSystemTime(file: *const u64, utc: *mut SYSTEMTIME) -> i32;
    fn SystemTimeToTzSpecificLocalTime(
        zone: *const std::ffi::c_void,
        utc: *const SYSTEMTIME,
        local: *mut SYSTEMTIME,
    ) -> i32;
    fn GetLocalTime(lpSystemTime: *mut SYSTEMTIME);
}

pub fn log_path() -> PathBuf {
    AppSettings::dir_path().join("app.log")
}

fn timestamp_now() -> String {
    unsafe {
        let mut st = SYSTEMTIME {
            wYear: 0,
            wMonth: 0,
            wDayOfWeek: 0,
            wDay: 0,
            wHour: 0,
            wMinute: 0,
            wSecond: 0,
            wMilliseconds: 0,
        };
        GetLocalTime(&mut st);
        format_stamp(st)
    }
}

pub fn local_timestamp(epoch: u64) -> Option<String> {
    let file = epoch.checked_add(11644473600)?.checked_mul(10_000_000)?;
    unsafe {
        let mut utc = std::mem::zeroed();
        let mut local = std::mem::zeroed();
        if FileTimeToSystemTime(&file, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(ptr::null(), &utc, &mut local) == 0
        {
            return None;
        }
        Some(format_stamp(local))
    }
}

/// Inverse of the local timestamp in diagnostic logs. Reject invalid dates.
pub fn log_epoch(stamp: &str) -> Option<u64> {
    let mut fields = stamp.split(['-', ' ', ':']);
    let mut number = || fields.next()?.parse::<u16>().ok();
    let local = SYSTEMTIME {
        wYear: number()?,
        wMonth: number()?,
        wDayOfWeek: 0,
        wDay: number()?,
        wHour: number()?,
        wMinute: number()?,
        wSecond: number()?,
        wMilliseconds: 0,
    };
    if fields.next().is_some() {
        return None;
    }
    unsafe {
        let mut utc = std::mem::zeroed();
        let mut file = 0u64;
        if TzSpecificLocalTimeToSystemTime(ptr::null(), &local, &mut utc) == 0
            || SystemTimeToFileTime(&utc, &mut file) == 0
        {
            return None;
        }
        (file / 10_000_000).checked_sub(11644473600)
    }
}

fn format_stamp(st: SYSTEMTIME) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    )
}

pub fn log_line(tag: &str, msg: &str) {
    let dir = AppSettings::dir_path();
    let _ = fs::create_dir_all(&dir);
    let path = log_path();

    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() >= MAX_LOG_BYTES {
            let old = dir.join("app.prev.log");
            let _ = fs::remove_file(&old);
            let _ = fs::rename(&path, &old);
        }
    }

    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "[{}] [{}] {}", timestamp_now(), tag, msg);
    }
}

pub fn open_log_file() {
    let path = log_path();
    if !path.exists() {
        log_line("INFO", "Diagnostic log initialized");
    }
    let op = wide("open");
    let file = wide(&path.to_string_lossy());
    unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            op.as_ptr(),
            file.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOW,
        );
    }
}
