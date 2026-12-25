//! Anti-cheat-safe wireless mouse HID battery & configuration interface.
//! Opens ONLY the vendor control collection (UsagePage 0xFF02, 17-byte reports)
//! briefly during each poll and closes the handle immediately afterward.
//! Never opens or hooks the mouse pointer HID collection (0x0001:0x0002).

use std::ptr;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::win32::*;

const SUPPORTED_VIDS: [u16; 2] = [0x373B, 0x3554];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DpiFormat {
    Standard,
    Paw3950Ultra,
    Unknown,
}

impl DpiFormat {
    // Each axis has a low byte and a nibble containing the two upper
    // bits, a range flag, and a doubling flag. The UI displays X DPI.
    fn decode(self, bytes: [u8; 4]) -> Option<u32> {
        if bytes.into_iter().fold(0u8, u8::wrapping_add) != 0x55 {
            return None;
        }
        let mode = bytes[2];
        let raw = u32::from(bytes[0]) | (u32::from(mode & 0x0c) << 6);
        let base = match self {
            Self::Paw3950Ultra if mode & 2 != 0 => 10_050 + raw * 50,
            Self::Paw3950Ultra => (raw + 1) * 10,
            Self::Standard => (raw + 1) * 50,
            Self::Unknown => return None,
        };
        let dpi = base << (mode & 1);
        (dpi <= 42_000).then_some(dpi)
    }

    // Write equal X and Y values, preserving the existing single-DPI control.
    fn encode(self, dpi: u32) -> Option<[u8; 4]> {
        if dpi == 0 || dpi > 42_000 {
            return None;
        }
        let double = dpi > 30_000;
        let base = if double { dpi / 2 } else { dpi };
        let (raw, range) = match self {
            Self::Paw3950Ultra if base > 10_000 => (base.checked_sub(10_050)? / 50, 2),
            Self::Paw3950Ultra => ((base / 10).checked_sub(1)?, 0),
            Self::Standard => ((base / 50).checked_sub(1)?, 0),
            Self::Unknown => return None,
        };
        let lo = raw as u8;
        let axis = ((raw >> 8) as u8) << 2 | range | u8::from(double);
        let mode = axis | (axis << 4);
        let check = 0x55u8.wrapping_sub(lo.wrapping_add(lo).wrapping_add(mode));
        let bytes = [lo, lo, mode, check];
        // Never silently truncate a requested setting to a different value.
        (self.decode(bytes) == Some(dpi)).then_some(bytes)
    }

    pub fn adjusted(self, current: u32, delta: i32) -> Option<u32> {
        let min = if self == Self::Paw3950Ultra { 10 } else { 50 };
        let limit = if self == Self::Paw3950Ultra {
            42_000
        } else {
            26_000
        };
        // Allow stepping down from an existing high preset without jumping to the limit.
        let target = current
            .saturating_add_signed(delta)
            .clamp(min, limit.max(current));
        if target == current {
            return None;
        }
        let step = match target {
            30_001.. => 100,
            ..=10_000 if self == Self::Paw3950Ultra => 10,
            _ => 50,
        };
        let next = if delta > 0 {
            target.div_ceil(step) * step
        } else {
            target / step * step
        };
        (next != current && self.encode(next).is_some()).then_some(next)
    }
}

#[derive(Clone, Debug)]
pub struct DetectedDevice {
    pub key: String,
    pub serial: Option<String>,
    pub product_name: String,
    pub path: Vec<u16>,
}

#[derive(Clone, Debug)]
pub struct BatteryReading {
    pub device_key: String,
    pub product_name: String,
    pub percent: i32, // Filtered firmware level
    pub estimated: bool,
    pub raw_percent: i32, // Raw firmware % directly from mouse
    pub charging: bool,
    pub voltage_mv: i32,
    pub polling_hz: u32, // Live polling rate in Hz (e.g. 1000, 2000, 4000, 8000), 0 if unknown
    pub dpi: u32,        // Live active DPI (e.g. 800, 1600), 0 if unknown
    pub dpi_format: DpiFormat,
    pub dpi_stages: Vec<u32>, // Onboard DPI stages read from mouse (e.g. [400, 800, 1600, 3200])
    pub dpi_stage_idx: usize, // Active 0-based DPI stage index
    pub awake: bool,
    pub updated_epoch: u64,
}

pub fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn get_idle_seconds() -> f64 {
    unsafe {
        let mut lii = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        if GetLastInputInfo(&mut lii) == 0 {
            return 0.0;
        }
        let now = GetTickCount();
        now.wrapping_sub(lii.dwTime) as f64 / 1000.0
    }
}

// Stable local identifier. Keep raw HID paths and serials out of diagnostics.
fn identity_hash(value: &str) -> u64 {
    value.bytes().fold(0xcbf29ce484222325, |hash, byte| {
        (hash ^ byte as u64).wrapping_mul(0x100000001b3)
    })
}

pub fn enumerate_devices() -> Vec<DetectedDevice> {
    let mut devices = Vec::new();
    unsafe {
        let mut hid_guid = GUID::default();
        HidD_GetHidGuid(&mut hid_guid);

        let set = SetupDiGetClassDevsW(
            &hid_guid,
            ptr::null(),
            ptr::null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        );
        if set.is_null() || set == INVALID_HANDLE_VALUE {
            return devices;
        }

        let mut idx = 0u32;
        loop {
            let mut if_data = SP_DEVICE_INTERFACE_DATA {
                cbSize: std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                InterfaceClassGuid: GUID::default(),
                Flags: 0,
                Reserved: 0,
            };
            if SetupDiEnumDeviceInterfaces(set, ptr::null_mut(), &hid_guid, idx, &mut if_data) == 0
            {
                break;
            }
            idx += 1;

            let mut req_size = 0u32;
            SetupDiGetDeviceInterfaceDetailW(
                set,
                &mut if_data,
                ptr::null_mut(),
                0,
                &mut req_size,
                ptr::null_mut(),
            );
            if req_size < 8 || req_size > 4096 {
                continue;
            }

            let mut buf = vec![0u8; req_size as usize];
            // On x64 Windows, SP_DEVICE_INTERFACE_DETAIL_DATA_W.cbSize == 8
            buf[0..4].copy_from_slice(&8u32.to_le_bytes());

            if SetupDiGetDeviceInterfaceDetailW(
                set,
                &mut if_data,
                buf.as_mut_ptr(),
                req_size,
                &mut req_size,
                ptr::null_mut(),
            ) == 0
            {
                continue;
            }

            // DevicePath UTF-16 starts at byte offset 4
            let path_u16: Vec<u16> = buf[4..]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .take_while(|&ch| ch != 0)
                .chain(std::iter::once(0))
                .collect();

            let path_str = String::from_utf16_lossy(&path_u16[..path_u16.len().saturating_sub(1)])
                .to_ascii_lowercase();
            if !path_str.contains("vid_373b") && !path_str.contains("vid_3554") {
                continue;
            }

            let handle = CreateFileW(
                path_u16.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                ptr::null_mut(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                ptr::null_mut(),
            );
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                continue;
            }

            let mut attr = HIDD_ATTRIBUTES {
                Size: std::mem::size_of::<HIDD_ATTRIBUTES>() as u32,
                VendorID: 0,
                ProductID: 0,
                VersionNumber: 0,
            };
            let ok_attr = HidD_GetAttributes(handle, &mut attr) != 0;

            let mut caps = HIDP_CAPS::default();
            let mut ok_caps = false;
            if ok_attr && SUPPORTED_VIDS.contains(&attr.VendorID) {
                let mut pp: *mut std::ffi::c_void = ptr::null_mut();
                if HidD_GetPreparsedData(handle, &mut pp) != 0 && !pp.is_null() {
                    HidP_GetCaps(pp, &mut caps);
                    HidD_FreePreparsedData(pp);
                    ok_caps = caps.UsagePage == 0xFF02
                        && caps.InputReportByteLength == 17
                        && caps.OutputReportByteLength == 17;
                }
            }

            if ok_caps {
                let mut prod_buf = [0u16; 128];
                let prod = if HidD_GetProductString(
                    handle,
                    prod_buf.as_mut_ptr(),
                    (prod_buf.len() * 2) as u32,
                ) != 0
                {
                    let len = prod_buf.iter().position(|&c| c == 0).unwrap_or(0);
                    String::from_utf16_lossy(&prod_buf[..len])
                        .trim()
                        .to_string()
                } else {
                    String::new()
                };

                let mut serial_buf = [0u16; 128];
                let serial = if HidD_GetSerialNumberString(handle, serial_buf.as_mut_ptr(), 256)
                    != 0
                {
                    let n = serial_buf.iter().position(|&c| c == 0).unwrap_or(128);
                    let value = String::from_utf16_lossy(&serial_buf[..n])
                        .trim()
                        .to_ascii_lowercase();
                    (value.len() >= 6 && value.chars().any(|c| c != '0') && value != "1234567890")
                        .then(|| {
                            format!(
                                "{:04X}:{:04X}@{:016x}",
                                attr.VendorID,
                                attr.ProductID,
                                identity_hash(&value)
                            )
                        })
                } else {
                    None
                };
                let key = format!(
                    "{:04X}:{:04X}#{:016x}",
                    attr.VendorID,
                    attr.ProductID,
                    identity_hash(&path_str)
                );
                let product_name = if prod.is_empty() {
                    "Wireless Mouse".to_string()
                } else {
                    prod
                };

                devices.push(DetectedDevice {
                    key,
                    serial,
                    product_name,
                    path: path_u16,
                });
            }

            CloseHandle(handle);
        }

        SetupDiDestroyDeviceInfoList(set);
    }

    // Prefer 8K dongle first, then other dongles, then wired/direct mice, deterministic key tie-break
    devices.sort_by(|a, b| {
        let rank = |d: &DetectedDevice| -> u8 {
            let low = d.product_name.to_ascii_lowercase();
            if low.contains("8k") && !low.contains("wired") {
                0
            } else if low.contains("4k")
                || low.contains("2k")
                || low.contains("1k")
                || low.contains("dongle")
                || low.contains("receiver")
            {
                1
            } else {
                2
            }
        };
        rank(a).cmp(&rank(b)).then_with(|| a.key.cmp(&b.key))
    });

    devices
}

/// Zero-RF dongle-only check (cmd 0x03): reads the dongle's cached online flag in <2ms
/// without waking or transmitting over 2.4GHz RF to the mouse.
pub fn check_dongle_online(dev: &DetectedDevice) -> Option<bool> {
    unsafe {
        let handle = CreateFileW(
            dev.path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null_mut(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            ptr::null_mut(),
        );
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let resp = send_and_read(handle, 0x03, 180);
        CloseHandle(handle);
        let r = resp?;
        if r[1] == 0x03 && r[2] == 0x00 {
            Some(r[6] != 0)
        } else {
            None
        }
    }
}

pub fn query_device(
    dev: &DetectedDevice,
    timeout_ms: u32,
    format: DpiFormat,
) -> Option<BatteryReading> {
    read_device(dev, timeout_ms, false, format)
}

/// Background checks may only contact an already-online receiver.
pub fn query_online(dev: &DetectedDevice, format: DpiFormat) -> Option<BatteryReading> {
    read_device(dev, 700, true, format)
}

fn read_device(
    dev: &DetectedDevice,
    timeout_ms: u32,
    require_online: bool,
    format: DpiFormat,
) -> Option<BatteryReading> {
    unsafe {
        let handle = CreateFileW(
            dev.path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null_mut(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            ptr::null_mut(),
        );
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return None;
        }

        // Fast online ping (cmd 0x03)
        let mut dongle_online = false;
        if let Some(online_resp) = send_and_read(handle, 0x03, 220) {
            if online_resp[1] == 0x03 && online_resp[2] == 0x00 {
                dongle_online = online_resp[6] != 0;
                let label = dev.product_name.to_ascii_lowercase();
                if !dongle_online && (label.contains("dongle") || label.contains("receiver")) {
                    CloseHandle(handle);
                    return None;
                }
            }
        }

        if require_online && !dongle_online {
            CloseHandle(handle);
            return None;
        }
        let bat_timeout = if dongle_online {
            timeout_ms
        } else {
            timeout_ms.min(350)
        };
        let resp = send_and_read(handle, 0x04, bat_timeout);

        let resp = match resp {
            Some(r) => r,
            None => {
                CloseHandle(handle);
                return None;
            }
        };
        if (resp[0] != 0x08 && resp[0] != 0x09) || resp[1] != 0x04 || resp[2] != 0x00 {
            CloseHandle(handle);
            return None;
        }

        let pct = resp[6] as i32;
        let charging = resp[7] != 0;
        let mv_big = ((resp[8] as i32) << 8) | (resp[9] as i32);
        let mv_lit = ((resp[9] as i32) << 8) | (resp[8] as i32);
        let mv = if (2500..=4600).contains(&mv_big) {
            mv_big
        } else if (2500..=4600).contains(&mv_lit) {
            mv_lit
        } else {
            0
        };

        if pct > 100 || (pct == 0 && mv == 0) {
            CloseHandle(handle);
            return None;
        }

        // Read-only flash telemetry: polling rate (0x0000) & onboard DPI stages (0x0002/0x0004/0x000C)
        let (polling_hz, dpi, dpi_stages, dpi_stage_idx) = read_polling_and_dpi(handle, format);
        CloseHandle(handle);

        Some(BatteryReading {
            device_key: dev.key.clone(),
            product_name: dev.product_name.clone(),
            percent: pct,
            raw_percent: pct,
            estimated: false,
            charging,
            voltage_mv: mv,
            polling_hz,
            dpi,
            dpi_format: format,
            dpi_stages,
            dpi_stage_idx,
            awake: true,
            updated_epoch: now_epoch_secs(),
        })
    }
}

/// Switches the mouse's active onboard DPI stage index (0-based) via vendor OP_WRITE (0x07)
/// to register 0x0004 (`[idx, 0x55 - idx]`). Does not alter your saved DPI values.
pub fn set_dpi_stage(dev: &DetectedDevice, stage_idx: u8) -> bool {
    unsafe {
        let handle = CreateFileW(
            dev.path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null_mut(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            ptr::null_mut(),
        );
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut req = [0u8; 17];
        req[0] = 0x08; // Report ID
        req[1] = 0x07; // OP_WRITE
        req[2] = 0x00; // CTX
        req[3] = 0x00; // ADDR_H
        req[4] = 0x04; // ADDR_L (currentDpiIndex)
        req[5] = 0x02; // LEN = 2
        req[6] = stage_idx;
        req[7] = 0x55u8.wrapping_sub(stage_idx);
        let sum: u8 = req[..16].iter().fold(0u8, |a, &b| a.wrapping_add(b));
        req[16] = 0x55u8.wrapping_sub(sum);

        let resp = send_raw_and_read(handle, &req, 0x07, 500);
        CloseHandle(handle);
        matches!(resp, Some(r) if r[1] == 0x07 && r[2] == 0x00)
    }
}

/// Write a single preset using the format that decoded the current live reading.
pub fn set_stage_dpi_value(
    dev: &DetectedDevice,
    stage_idx: u8,
    dpi: u32,
    format: DpiFormat,
) -> bool {
    let Some(bytes) = format.encode(dpi).filter(|_| stage_idx < 6) else {
        return false;
    };
    let addr = 0x000Cu16 + (stage_idx as u16) * 4;

    unsafe {
        let handle = CreateFileW(
            dev.path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null_mut(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            ptr::null_mut(),
        );
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut req = [0u8; 17];
        req[0] = 0x08; // Report ID
        req[1] = 0x07; // OP_WRITE
        req[2] = 0x00; // CTX
        req[3] = (addr >> 8) as u8;
        req[4] = (addr & 0xFF) as u8;
        req[5] = 0x04; // LEN = 4 bytes
        req[6..10].copy_from_slice(&bytes);
        let sum: u8 = req[..16].iter().fold(0u8, |a, &b| a.wrapping_add(b));
        req[16] = 0x55u8.wrapping_sub(sum);

        let resp = send_raw_and_read(handle, &req, 0x07, 500);
        CloseHandle(handle);
        matches!(resp, Some(r) if r[1] == 0x07 && r[2] == 0x00)
    }
}

/// Switches the mouse's hardware polling rate via vendor OP_WRITE (0x07) to register 0x0000
/// (`[rate_code, 0x55 - rate_code]`).
pub fn set_polling_hz(dev: &DetectedDevice, hz: u32) -> bool {
    let rate_code: u8 = match hz {
        125 => 0x08,
        250 => 0x04,
        500 => 0x02,
        1000 => 0x01,
        2000 => 0x10,
        4000 => 0x20,
        8000 => 0x40,
        _ => return false,
    };
    unsafe {
        let handle = CreateFileW(
            dev.path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null_mut(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            ptr::null_mut(),
        );
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut req = [0u8; 17];
        req[0] = 0x08; // Report ID
        req[1] = 0x07; // OP_WRITE
        req[2] = 0x00; // CTX
        req[3] = 0x00; // ADDR_H
        req[4] = 0x00; // ADDR_L (pollingHz)
        req[5] = 0x02; // LEN = 2 bytes
        req[6] = rate_code;
        req[7] = 0x55u8.wrapping_sub(rate_code);
        let sum: u8 = req[..16].iter().fold(0u8, |a, &b| a.wrapping_add(b));
        req[16] = 0x55u8.wrapping_sub(sum);

        let resp = send_raw_and_read(handle, &req, 0x07, 500);
        CloseHandle(handle);
        matches!(resp, Some(r) if r[1] == 0x07 && r[2] == 0x00)
    }
}

/// Strictly read-only vendor flash query (opcode 0x08) for active polling rate & all DPI stages.
unsafe fn read_polling_and_dpi(handle: HANDLE, format: DpiFormat) -> (u32, u32, Vec<u32>, usize) {
    let Some(r0) = send_read_flash(handle, 0, 6, 300).filter(|r| r[1] == 8 && r[2] == 0) else {
        return (0, 0, Vec::new(), 0);
    };
    let hz = if r0[6].wrapping_add(r0[7]) == 0x55 {
        match r0[6] {
            0x08 => 125,
            0x04 => 250,
            0x02 => 500,
            0x01 => 1000,
            0x10 => 2000,
            0x20 => 4000,
            0x40 => 8000,
            _ => 0,
        }
    } else {
        0
    };

    let count = r0[8];
    let active = r0[10] as usize;
    if format == DpiFormat::Unknown
        || count.wrapping_add(r0[9]) != 0x55
        || !(1..=6).contains(&count)
        || r0[10].wrapping_add(r0[11]) != 0x55
        || active >= count as usize
    {
        return (hz, 0, Vec::new(), 0);
    }

    // Never collapse the list around an unreadable preset. A shifted index
    // would select or overwrite the wrong onboard stage.
    let mut stages = Vec::with_capacity(count as usize);
    for index in 0..count {
        let addr = 0x000c + u16::from(index) * 4;
        let value = send_read_flash(handle, addr, 4, 250)
            .filter(|r| {
                r[1] == 8 && r[2] == 0 && u16::from_be_bytes([r[3], r[4]]) == addr && r[5] == 4
            })
            .and_then(|r| format.decode([r[6], r[7], r[8], r[9]]));
        let Some(dpi) = value else {
            return (hz, 0, Vec::new(), 0);
        };
        stages.push(dpi);
    }
    (hz, stages[active], stages, active)
}

unsafe fn send_read_flash(handle: HANDLE, addr: u16, len: u8, timeout_ms: u32) -> Option<[u8; 17]> {
    let mut req = [0u8; 17];
    req[0] = 0x08;
    req[1] = 0x08; // ReadFlashData (read-only)
    req[2] = 0x00;
    req[3] = (addr >> 8) as u8;
    req[4] = (addr & 0xFF) as u8;
    req[5] = len;
    let sum: u8 = req[..16].iter().fold(0u8, |a, &b| a.wrapping_add(b));
    req[16] = 0x55u8.wrapping_sub(sum);
    send_raw_and_read(handle, &req, 0x08, timeout_ms)
}

unsafe fn send_and_read(handle: HANDLE, cmd: u8, timeout_ms: u32) -> Option<[u8; 17]> {
    let mut req = [0u8; 17];
    req[0] = 0x08;
    req[1] = cmd;
    req[16] = 0x55u8.wrapping_sub(0x08u8.wrapping_add(cmd));
    send_raw_and_read(handle, &req, cmd, timeout_ms)
}

unsafe fn send_raw_and_read(
    handle: HANDLE,
    req: &[u8; 17],
    cmd: u8,
    timeout_ms: u32,
) -> Option<[u8; 17]> {
    HidD_FlushQueue(handle);

    let mut r_ev = CreateEventW(ptr::null_mut(), 1, 0, ptr::null());
    if r_ev.is_null() {
        return None;
    }

    let mut buf = [0u8; 17];
    let mut r_ov = OVERLAPPED {
        Internal: 0,
        InternalHigh: 0,
        Offset: 0,
        OffsetHigh: 0,
        hEvent: r_ev,
    };
    let mut read_bytes = 0u32;
    let mut read_done = ReadFile(handle, buf.as_mut_ptr(), 17, &mut read_bytes, &mut r_ov) != 0;
    let read_err = GetLastError();
    if !read_done && read_err != ERROR_IO_PENDING {
        CloseHandle(r_ev);
        return None;
    }

    let mut sent = HidD_SetOutputReport(handle, req.as_ptr(), 17) != 0;
    if !sent {
        sent = write_overlapped(handle, &req, 250);
    }
    if !sent {
        if !read_done {
            CancelIoEx(handle, ptr::null_mut());
            GetOverlappedResult(handle, &mut r_ov, &mut read_bytes, 1);
        }
        CloseHandle(r_ev);
        return None;
    }

    let start = Instant::now();
    for _ in 0..4 {
        if !read_done {
            let elapsed = start.elapsed().as_millis() as u32;
            if elapsed >= timeout_ms {
                CancelIoEx(handle, ptr::null_mut());
                GetOverlappedResult(handle, &mut r_ov, &mut read_bytes, 1);
                CloseHandle(r_ev);
                return None;
            }
            let wait = WaitForSingleObject(r_ev, timeout_ms - elapsed);
            if wait == WAIT_OBJECT_0 {
                read_done = GetOverlappedResult(handle, &mut r_ov, &mut read_bytes, 0) != 0;
            } else {
                CancelIoEx(handle, ptr::null_mut());
                GetOverlappedResult(handle, &mut r_ov, &mut read_bytes, 1);
                CloseHandle(r_ev);
                return None;
            }
        }

        if read_done && read_bytes >= 17 && (buf[0] == 0x08 || buf[0] == 0x09) && buf[1] == cmd {
            CloseHandle(r_ev);
            return Some(buf);
        }

        // Unrelated report arrived; re-arm read
        CloseHandle(r_ev);
        r_ev = CreateEventW(ptr::null_mut(), 1, 0, ptr::null());
        if r_ev.is_null() {
            return None;
        }
        buf = [0u8; 17];
        r_ov = OVERLAPPED {
            Internal: 0,
            InternalHigh: 0,
            Offset: 0,
            OffsetHigh: 0,
            hEvent: r_ev,
        };
        read_done = ReadFile(handle, buf.as_mut_ptr(), 17, &mut read_bytes, &mut r_ov) != 0;
        if !read_done && GetLastError() != ERROR_IO_PENDING {
            CloseHandle(r_ev);
            return None;
        }
    }

    if !read_done {
        CancelIoEx(handle, ptr::null_mut());
        GetOverlappedResult(handle, &mut r_ov, &mut read_bytes, 1);
    }
    CloseHandle(r_ev);
    None
}

unsafe fn write_overlapped(handle: HANDLE, req: &[u8; 17], timeout_ms: u32) -> bool {
    let w_ev = CreateEventW(ptr::null_mut(), 1, 0, ptr::null());
    if w_ev.is_null() {
        return false;
    }
    let mut w_ov = OVERLAPPED {
        Internal: 0,
        InternalHigh: 0,
        Offset: 0,
        OffsetHigh: 0,
        hEvent: w_ev,
    };
    let mut written = 0u32;
    let mut ok = WriteFile(handle, req.as_ptr(), 17, &mut written, &mut w_ov) != 0;
    if !ok && GetLastError() == ERROR_IO_PENDING {
        if WaitForSingleObject(w_ev, timeout_ms) == WAIT_OBJECT_0 {
            ok = GetOverlappedResult(handle, &mut w_ov, &mut written, 0) != 0;
        } else {
            CancelIoEx(handle, ptr::null_mut());
            GetOverlappedResult(handle, &mut w_ov, &mut written, 1);
        }
    }
    CloseHandle(w_ev);
    ok && written == 17
}

#[cfg(test)]
mod dpi_tests {
    use super::DpiFormat::*;

    #[test]
    fn a9_air_onboard_presets_round_trip_exactly() {
        for (bytes, dpi) in [
            ([39, 39, 0, 7], 400),
            ([79, 79, 0, 183], 800),
            ([159, 159, 0, 23], 1600),
            ([63, 63, 68, 147], 3200),
        ] {
            assert_eq!(Paw3950Ultra.decode(bytes), Some(dpi));
            assert_eq!(Paw3950Ultra.encode(dpi), Some(bytes));
        }
    }

    #[test]
    fn ultra_switches_ranges_without_losing_high_bits() {
        assert_eq!(Paw3950Ultra.encode(10_050), Some([0, 0, 0x22, 0x33]));
        assert_eq!(Paw3950Ultra.encode(16_000), Some([119, 119, 0x22, 0x45]));
        assert_eq!(Paw3950Ultra.encode(42_000), Some([219, 219, 0x33, 0x6c]));
        for dpi in (10..=10_000)
            .step_by(10)
            .chain((10_050..=30_000).step_by(50))
            .chain((30_100..=42_000).step_by(100))
        {
            let bytes = Paw3950Ultra.encode(dpi).unwrap();
            assert_eq!(Paw3950Ultra.decode(bytes), Some(dpi));
        }
    }

    #[test]
    fn x1_pro_preserves_standard_units() {
        assert_eq!(Standard.decode([31, 31, 0, 23]), Some(1600));
        assert_eq!(Standard.encode(1600), Some([31, 31, 0, 23]));
        assert_eq!(Standard.decode([63, 63, 68, 147]), Some(16_000));
        assert_eq!(Standard.encode(16_000), Some([63, 63, 68, 147]));
        assert_eq!(Standard.adjusted(1600, 50), Some(1650));
    }

    #[test]
    fn adjustments_use_displayed_dpi_and_reject_invalid_presets() {
        assert_eq!(Paw3950Ultra.adjusted(1600, -50), Some(1550));
        assert_eq!(Paw3950Ultra.adjusted(1610, 100), Some(1710));
        assert_eq!(Paw3950Ultra.adjusted(10_000, 50), Some(10_050));
        assert_eq!(Paw3950Ultra.adjusted(10_050, -50), Some(10_000));
        assert_eq!(Paw3950Ultra.adjusted(30_000, 50), Some(30_100));
        assert_eq!(Paw3950Ultra.adjusted(42_000, 50), None);
        assert_eq!(Paw3950Ultra.decode([159, 159, 0, 24]), None);
        for value in [0, 9, 10_010, 30_050, 42_100] {
            assert_eq!(Paw3950Ultra.encode(value), None);
        }
        assert_eq!(Unknown.encode(800), None);
        assert_eq!(Unknown.decode([79, 79, 0, 183]), None);
    }
}
