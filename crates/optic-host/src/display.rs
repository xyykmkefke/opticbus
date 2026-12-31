//! Monitor identity for the calibration key.
//!
//! The calibration record is keyed by `device_key(camera_name, monitor_hash)`. The monitor hash is
//! FNV-1a over the primary display device's interface path (`\\?\DISPLAY#...`), which changes
//! when the monitor moves to a different port or a different panel is attached.

use windows::core::PCWSTR;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{
    EnumDisplayDevicesW, GetMonitorInfoW, MonitorFromPoint, DISPLAY_DEVICEW, MONITORINFO,
    MONITORINFOEXW, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN,
};

/// FNV-1a 64-bit hash.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn interface_path(device_name: PCWSTR, index: u32) -> Option<String> {
    let mut dd = DISPLAY_DEVICEW {
        cb: core::mem::size_of::<DISPLAY_DEVICEW>() as u32,
        ..Default::default()
    };
    // EDD_GET_DEVICE_INTERFACE_NAME = 0x1: DeviceID becomes the interface path.
    let ok = unsafe { EnumDisplayDevicesW(device_name, index, &mut dd, 0x1) };
    if !ok.as_bool() {
        return None;
    }
    let end = dd
        .DeviceID
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(dd.DeviceID.len());
    if end == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&dd.DeviceID[..end]))
}

/// Primary monitor rectangle in virtual-screen coordinates `[left, top, right, bottom]`.
pub fn primary_monitor_rect() -> Option<[i32; 4]> {
    let hmon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    if hmon.0.is_null() {
        return None;
    }
    let mut mi = MONITORINFOEXW {
        monitorInfo: MONITORINFO {
            cbSize: core::mem::size_of::<MONITORINFOEXW>() as u32,
            ..Default::default()
        },
        ..Default::default()
    };
    let ok = unsafe { GetMonitorInfoW(hmon, &mut mi.monitorInfo as *mut MONITORINFO) };
    if !ok.as_bool() {
        return None;
    }
    let r = mi.monitorInfo.rcMonitor;
    Some([r.left, r.top, r.right, r.bottom])
}

/// Virtual desktop rectangle `[left, top, width, height]` across all monitors.
pub fn virtual_screen_rect() -> [i32; 4] {
    unsafe {
        [
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        ]
    }
}

/// Interface path of the primary display device (`\\?\DISPLAY#...`), when one is present.
pub fn primary_monitor_id() -> Option<String> {
    let hmon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    if !hmon.0.is_null() {
        let mut mi = MONITORINFOEXW {
            monitorInfo: MONITORINFO {
                cbSize: core::mem::size_of::<MONITORINFOEXW>() as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(hmon, &mut mi.monitorInfo as *mut MONITORINFO) }.as_bool() {
            if let Some(id) = interface_path(PCWSTR(mi.szDevice.as_ptr()), 0) {
                return Some(id);
            }
        }
    }
    // Fallback: first display adapter (the old behavior).
    interface_path(PCWSTR::null(), 0)
}

/// Stable hash of the primary monitor identity; `0` when the display cannot be enumerated.
pub fn primary_monitor_hash() -> u64 {
    match primary_monitor_id() {
        Some(id) => fnv1a(id.as_bytes()),
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv1a_is_stable_and_distinguishes_inputs() {
        assert_eq!(fnv1a(b"abc"), fnv1a(b"abc"));
        assert_ne!(fnv1a(b"abc"), fnv1a(b"abd"));
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
    }

    #[test]
    fn virtual_screen_rect_is_non_negative_and_consistent() {
        let r = virtual_screen_rect();
        assert!(r[2] > 0 && r[3] > 0, "virtual screen {r:?}");
        if let Some(p) = primary_monitor_rect() {
            assert!(p[2] > p[0] && p[3] > p[1], "primary rect {p:?}");
        }
    }

    #[test]
    fn primary_monitor_probe_is_deterministic() {
        let a = primary_monitor_hash();
        let b = primary_monitor_hash();
        assert_eq!(a, b);
        println!("monitor id = {:?} hash = {:#x}", primary_monitor_id(), a);
        if let Some(id) = primary_monitor_id() {
            assert!(id.starts_with("\\\\?\\"), "unexpected interface path: {id}");
            assert_eq!(a, fnv1a(id.as_bytes()));
            assert_ne!(a, 0);
        }
    }
}
