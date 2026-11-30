//! Lightweight, read-only GitHub Releases update checker using Windows' built-in winhttp.dll.
//! Never downloads or executes binaries — only checks `releases/latest` and opens the
//! GitHub Release URL in the user's browser when clicked.

use std::ffi::c_void;
use std::ptr;

use crate::win32::*;

const REPO_OWNER: &str = "ahmadzamir1403";
const REPO_NAME: &str = "mouse-battery-taskbar";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
const INTERNET_DEFAULT_HTTPS_PORT: u16 = 443;

#[derive(Clone, Debug)]
pub struct UpdateInfo {
    pub latest_tag: String,
    pub release_url: String,
    pub is_newer: bool,
}

macro_rules! winhttp_fn {
    ($name:ident, $sig:ty) => {{
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::OnceLock;
        static MOD: OnceLock<usize> = OnceLock::new();
        static FP: AtomicUsize = AtomicUsize::new(0);
        let mut addr = FP.load(Ordering::Relaxed);
        if addr == 0 {
            let h = *MOD.get_or_init(|| {
                let w = wide("winhttp.dll");
                LoadLibraryW(w.as_ptr()) as usize
            }) as HMODULE;
            let cname = concat!(stringify!($name), "\0");
            addr = GetProcAddress(h, cname.as_ptr()) as usize;
            FP.store(addr, Ordering::Relaxed);
        }
        std::mem::transmute::<usize, $sig>(addr)
    }};
}

pub fn releases_page_url() -> String {
    format!("https://github.com/{}/{}/releases/latest", REPO_OWNER, REPO_NAME)
}

pub fn open_url_in_browser(url: &str) {
    let op = wide("open");
    let target = wide(url);
    unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            op.as_ptr(),
            target.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOW,
        );
    }
}

pub fn check_latest_release() -> Option<UpdateInfo> {
    let body = http_get_github_latest()?;
    let tag = extract_json_string(&body, "tag_name")?;
    let url = extract_json_string(&body, "html_url").unwrap_or_else(releases_page_url);
    let is_newer = parse_semver(&tag) > parse_semver(CURRENT_VERSION);
    Some(UpdateInfo {
        latest_tag: tag,
        release_url: url,
        is_newer,
    })
}

fn parse_semver(s: &str) -> (u32, u32, u32) {
    let trimmed = s.trim().trim_start_matches(['v', 'V']);
    let mut parts = trimmed.split('.');
    let major = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let patch = parts
        .next()
        .and_then(|p| p.split('-').next())
        .and_then(|p| p.parse().ok())
        .unwrap_or(0);
    (major, minor, patch)
}

fn extract_json_string(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{}\"", key);
    let start = json.find(&needle)? + needle.len();
    let rest = &json[start..];
    let colon = rest.find(':')?;
    let after_colon = rest[colon + 1..].trim_start();
    if !after_colon.starts_with('"') {
        return None;
    }
    let bytes = after_colon.as_bytes();
    let mut out = String::new();
    let mut i = 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && i + 1 < bytes.len() {
            out.push(bytes[i + 1] as char);
            i += 2;
        } else if b == b'"' {
            return Some(out);
        } else {
            out.push(b as char);
            i += 1;
        }
    }
    None
}

fn http_get_github_latest() -> Option<String> {
    unsafe {
        let open: unsafe extern "system" fn(*const u16, u32, *const u16, *const u16, u32) -> HANDLE =
            winhttp_fn!(WinHttpOpen, unsafe extern "system" fn(*const u16, u32, *const u16, *const u16, u32) -> HANDLE);
        let set_timeouts: unsafe extern "system" fn(HANDLE, i32, i32, i32, i32) -> BOOL =
            winhttp_fn!(WinHttpSetTimeouts, unsafe extern "system" fn(HANDLE, i32, i32, i32, i32) -> BOOL);
        let connect: unsafe extern "system" fn(HANDLE, *const u16, u16, u32) -> HANDLE =
            winhttp_fn!(WinHttpConnect, unsafe extern "system" fn(HANDLE, *const u16, u16, u32) -> HANDLE);
        let open_req: unsafe extern "system" fn(HANDLE, *const u16, *const u16, *const u16, *const u16, *const *const u16, u32) -> HANDLE =
            winhttp_fn!(WinHttpOpenRequest, unsafe extern "system" fn(HANDLE, *const u16, *const u16, *const u16, *const u16, *const *const u16, u32) -> HANDLE);
        let send_req: unsafe extern "system" fn(HANDLE, *const u16, u32, *mut c_void, u32, u32, usize) -> BOOL =
            winhttp_fn!(WinHttpSendRequest, unsafe extern "system" fn(HANDLE, *const u16, u32, *mut c_void, u32, u32, usize) -> BOOL);
        let recv_resp: unsafe extern "system" fn(HANDLE, *mut c_void) -> BOOL =
            winhttp_fn!(WinHttpReceiveResponse, unsafe extern "system" fn(HANDLE, *mut c_void) -> BOOL);
        let read_data: unsafe extern "system" fn(HANDLE, *mut u8, u32, *mut u32) -> BOOL =
            winhttp_fn!(WinHttpReadData, unsafe extern "system" fn(HANDLE, *mut u8, u32, *mut u32) -> BOOL);
        let close_h: unsafe extern "system" fn(HANDLE) -> BOOL =
            winhttp_fn!(WinHttpCloseHandle, unsafe extern "system" fn(HANDLE) -> BOOL);

        let ua = wide(&format!("MouseBatteryTaskbar/{}", CURRENT_VERSION));
        let h_session = open(
            ua.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            ptr::null(),
            ptr::null(),
            0,
        );
        if h_session.is_null() {
            return None;
        }
        set_timeouts(h_session, 4000, 4000, 4000, 4000);

        let host = wide("api.github.com");
        let h_conn = connect(h_session, host.as_ptr(), INTERNET_DEFAULT_HTTPS_PORT, 0);
        if h_conn.is_null() {
            close_h(h_session);
            return None;
        }

        let verb = wide("GET");
        let path = wide(&format!(
            "/repos/{}/{}/releases/latest",
            REPO_OWNER, REPO_NAME
        ));
        let h_req = open_req(
            h_conn,
            verb.as_ptr(),
            path.as_ptr(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if h_req.is_null() {
            close_h(h_conn);
            close_h(h_session);
            return None;
        }

        let headers = wide("Accept: application/vnd.github+json\r\n");
        let ok = send_req(
            h_req,
            headers.as_ptr(),
            (headers.len() - 1) as u32,
            ptr::null_mut(),
            0,
            0,
            0,
        ) != 0
            && recv_resp(h_req, ptr::null_mut()) != 0;

        let mut body = Vec::new();
        if ok {
            let mut chunk = [0u8; 4096];
            loop {
                let mut read = 0u32;
                if read_data(h_req, chunk.as_mut_ptr(), chunk.len() as u32, &mut read) == 0
                    || read == 0
                {
                    break;
                }
                body.extend_from_slice(&chunk[..read as usize]);
                if body.len() > 64 * 1024 {
                    break;
                }
            }
        }

        close_h(h_req);
        close_h(h_conn);
        close_h(h_session);

        if body.is_empty() {
            None
        } else {
            String::from_utf8(body).ok()
        }
    }
}
